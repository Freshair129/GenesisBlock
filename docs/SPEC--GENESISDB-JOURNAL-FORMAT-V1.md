---
status: draft
---

# SPEC — Journal Format v1 (framed WAL, sealed segments, commit-seq cursor)

**Status:** Draft (2026-08-17) · **Work packet:** WP-1.2 of [PLAN--GNSE-REMEDIATION-MULTIAGENT](PLAN--GNSE-REMEDIATION-MULTIAGENT.md) · **Semantics authority:** [ADR--GENESISDB-JOURNAL-HISTORY](adr/ADR--GENESISDB-JOURNAL-HISTORY.md) (accepted 2026-08-17 — this spec elaborates D1/D2/D4/D5 + I1/I2/I4/I7/I9; it decides bytes and mechanisms, never semantics)
**Complexity:** C-3 (Text → Doc → **this Diagram/Spec** → Code) · **Scope (H-lock):** `src/lib.rs` (WAL writer thread, `persist`/`persist_signed`, `events_since`, recovery, `save_state`), `docs/`, `tests/` · **Out of scope:** fold-based retention + bootstrap transfer channel (WP-1.3), `node_versions` (WP-2.1)

## 1. Frame format (active file and history segments)

The payload of every frame is the **unmodified serde_json `SignedEvent` bytes** exactly as today — I4 requires original bytes (verification over stored bytes; `events_since` serves them verbatim). Framing wraps; it never rewrites.

```
Frame (little-endian):
┌───────────────┬───────────────┬───────────────┬──────────────────────────┐
│ u32 len       │ u64 commit_seq│ u32 crc32c    │ payload[len]             │
│ (payload only)│ (unsigned hdr,│ (over seq +   │ = SignedEvent JSON bytes │
│               │  writer stamp)│  payload)     │   (unchanged)            │
└───────────────┴───────────────┴───────────────┴──────────────────────────┘
```

- `commit_seq` lives in the frame header, **outside signed bytes** (ADR D2): peer frames keep original signatures; `tx_from` = this stamp, always.
- CRC covers `commit_seq || payload` so a torn/bit-rotted tail is detected frame-precise; recovery truncates at the first bad frame of the **active** file (a bad frame inside a sealed segment is corruption → segment-level error, journal-only recovery falls back to the previous segment boundary + snapshot).
- The WAL-writer thread stamps `commit_seq` from one monotonic counter and the `WalMsg::Append` ack changes `Sender<bool>` → `Sender<Result<u64>>` (the stamp), so `CommitResult` and the projection consume the local frame seq (ADR D2.4).

## 2. File formats

```
wal/active.gwal                        journal/J000042.gseg
┌──────────────────────┐               ┌──────────────────────────────┐
│ FileHeader           │               │ SegHeader                    │
│  magic  "GWA1"       │               │  magic "GSG1"                │
│  u16 format_version=1│               │  u16 format_version = 1      │
│  u64 first_seq       │    seal       │  u8  kind (1=history,        │
├──────────────────────┤   ──────▶     │      2=base, 3=legacy_jsonl) │
│ Frame …              │               │  u8  codec (0=none, 1=zstd,  │
│ Frame …              │               │      2=lz4)                  │
│ (uncompressed,       │               │  u64 min_seq / u64 max_seq   │
│  append + group-     │               │  u32 frame_count             │
│  commit fsync)       │               ├──────────────────────────────┤
└──────────────────────┘               │ body: codec-compressed       │
                                       │   concatenation of frames    │
                                       ├──────────────────────────────┤
                                       │ Footer: sha256(uncompressed  │
                                       │  body) · u64 body_len ·      │
                                       │  u32 crc32c(header+footer)   │
                                       └──────────────────────────────┘
```

- Active file is uncompressed (append + fsync path unchanged: 1024/5 ms group commit). Compression happens once, at seal, over the whole body — zstd level capped on mobile profiles (encoder memory single-digit MB, ADR D1). Codec byte makes `lz4_flex` a non-breaking fallback if `zstd-sys` fails mobile CI.
- **Seal procedure (I9, executes on the WAL-writer thread via a new `WalMsg::Seal`):** write `JNNN.gseg.tmp` → fsync → rename → best-effort dir fsync → only then rotate `active.gwal` (close, create fresh with next `first_seq`), reusing PR #28's close/reopen dance. Manifest advance strictly after seal durability (I7). Startup deletes `*.tmp`, adopts-or-cleans orphan segments, truncates active-file overlap (sealed wins).
- Seal triggers: active file ≥ seal threshold (default 64 MiB desktop / 16 MiB mobile) or checkpoint.

## 3. Manifest (`state.json` additions)

```json
"journal": {
  "frontier": { "commit_seq": 18934102, "segment_id": 42, "offset": 12888 },
  "segments": [ { "id": 0, "kind": "legacy_jsonl", "min_seq": 0, "max_seq": 0, "bytes": 104857600 },
                { "id": 41, "kind": "history", "min_seq": 1, "max_seq": 90210, "bytes": 8388608 } ],
  "tx_epoch_start": 1,
  "format_version": 1
}
```

Replaces the landed byte-positional `wal_frontier {bytes, sha256}` (PR #100) as recovery cursor. **The prefix-integrity fallback is kept:** each manifest records the sha256 footer of the frontier segment; mismatch ⇒ distrust the frontier ⇒ full journal replay (ADR D5). Atomicity: existing `state.json` rename-last contract, unchanged.

## 4. Clock plumbing (ADR D2 mechanism decisions)

1. Counter re-seeds on open from max frame seq across manifest + active tail (no longer from `projection_state`).
2. `GenesisTransactionEvent.commit_sequence` → renamed field `origin_commit_seq` (serde alias `commit_sequence` for wire/legacy compat); both reconcile `fetch_max` sites retired; `applied_transactions` uniqueness re-keys to the **local frame seq** column (migration: `ALTER TABLE` add column, drop UNIQUE on origin value).
3. **`stable_frontier()` = last durable frame seq** (redefined per ADR). New accessor `txn_frontier()` = frame seq of the last `Event::Transaction`. `expected_frontier` CAS in `commit_transaction` is **re-based to `txn_frontier`** (transaction-lineage CAS survives interleaved ordinary writes; a frame-level CAS would spuriously fail on any concurrent add_node). REST `GET /v1/frontier` returns `{ "frame": u64, "txn": u64 }` (additive JSON; SDKs read `txn` where they read the old scalar — GBP1 note in CHANGELOG). Napi mirrors both.
4. Surfaces to update (enumerated by panel): `tests/unified_transaction_u3_tests.rs`, `tests/backup_restore_u9_tests.rs`, `tests/studio_contract_tests.rs`, REST `/v1/frontier`, napi `stable_frontier`, `CommitResult.commit_sequence` (now the frame stamp).

## 5. Sync wire (ADR D4 — cursor only; bootstrap channel is WP-1.3)

- `GossipMessage::PullRequest` gains `#[serde(default)] from_commit_seq: Option<u64>` beside `from_clock` (old peers deserialize fine; new responders serve whichever cursor is present, preferring `from_commit_seq`).
- `events_since` reads **across sealed history segments + active file** in frame order, filtering by `commit_seq` when the new cursor is given (Lamport filtering retained for legacy cursor). Relational-only transactions become servable (they now have a frame seq — closes the `event_time = None` gap).
- New response variant `GossipMessage::BeyondHorizon { horizon: u64 }` — emitted when `from_commit_seq < history_horizon`. Until WP-1.3 lands fold/retention, the horizon never advances past segment continuity, so this variant is wire-defined but not yet triggerable; the requester's handling (abandon delta-pull, mark peer needs-bootstrap) ships now, the bootstrap transfer itself in WP-1.3.

## 6. Migration (ADR §4)

On first open at bumped `SCHEMA_VERSION`: (1) verify/produce a durable snapshot at the current frontier; (2) stream-seal the existing `genesis-graph.wal` bytes as segment 0 `kind=legacy_jsonl` (bounded memory; compression deferrable under low storage; **never folded/dropped before that snapshot is verified** ); (3) create fresh `wal/active.gwal` at `first_seq = 1`; (4) write manifest with `tx_epoch_start = 1`. Segment 0 is recovery-only (replayed via the retained JSONL line parser, ≥ 2 releases), not `tx_as_of`-addressable. Lower-version engine opening a migrated DB fails closed: `SCHEMA_VERSION_UNSUPPORTED`.

### 6.1 Membership authorization preflight resource bound

Before constructing the journal-wide event vector required for source-order
authorization, preflight counts serialized payload bytes after segment
decompression and the number of top-level JSONL records or valid frames. It
covers the legacy `genesis-graph.wal`, legacy JSONL segments, framed history and
base segments, and `wal/active.gwal`; the active overlap at or below a base
frontier is excluded from authorization event accumulation as in normal
recovery. Production limits are 64 MiB aggregate payload and 100,000 records,
matching the existing fail-closed consensus-ledger bounds. A read-only size pass
checks legacy/active file lengths and each segment's declared uncompressed body
length before any whole-file read or decompression. It also bounds aggregate
uncompressed source bytes to the 64 MiB payload cap plus 16 bytes per allowed
record for frame/line structure. A single sealed-segment read is capped to that
source allowance plus the fixed 72-byte segment envelope and 1 MiB of LZ4
container overhead; its declared body length also bounds decompression. This
admits one maximum-size 64 MiB frame with its framing, while a 128 MiB reader-max
segment is rejected before its body is read. The scan then counts records and
exact payload lengths before the authorization vector is allocated. Both
collection-definition preflight scans use the same bounds and recheck source
metadata before each pass, so growth after counting is rejected before the
source is read again.

If either budget is exceeded, preflight fails closed before journal events are
accumulated. Membership-aware startup returns `RECOVERY_AUTH_REQUIRED` before
replay. Late membership configuration returns the same error after plain
single-node `open()` may already have replayed the journal locally; it rolls back
the staged roster and leaves membership disabled without undoing that local
state. Membership-aware backup restore returns `BACKUP_AUTH_REQUIRED` before
publishing the target. The journal is not rewritten. These limits bound source
input and journal-wide vector growth; they do not claim a measured peak-RSS
ceiling because JSON deserialization overhead varies by event shape. Oversized
retained journals require an operator-trusted migration or compaction before
multi-node recovery.

## 7. Verify gate (WP-1.2 `verify_command` set)

| Check | Command |
|---|---|
| Frame/segment round-trip incl. torn-tail truncation, orphan adoption, overlap rule (I9 crash matrix) | `cargo test --test journal_format_tests` |
| Legacy JSONL DB opens + migrates + reopens identically | `cargo test --test journal_migration_tests` |
| Tail replay still closes acked-write loss on the new cursor | `cargo test --test wal_tail_replay_tests` |
| Checkpoint/compaction behavior on new format | `cargo test --test wal_compaction_tests` |
| Sync serves frames across segments; legacy Lamport cursor still works; BeyondHorizon handling | `cargo test --test crdt_sync_tests` |
| Frontier surfaces (frame/txn split) | `cargo test --test unified_transaction_u3_tests --test backup_restore_u9_tests --test studio_contract_tests --test rest_api_tests --test napi_rest_parity_tests` |
| Everything else unbroken | `cargo test` + `npm test` |
| Mobile targets build with zstd in tree (**merge-blocking**, ADR D1) | `mobile-build.yml` green on all targets |
| Compression ratio measured for the authenticated compacted body; original JSONL size reported separately | `cargo run --release --features bins --bin industrial-audit` + journal size report in PR |

## 8. Implementation deviations (WP-1.2, recorded per the same-PR rule)

Implementation revealed four places where draft-1 was over- or under-specified; the code follows THESE rules:

1. **Prefix-integrity fallback superseded, not kept.** Draft-1 carried PR #100's sha256-prefix `SnapshotStale` machinery forward. With per-frame `commit_seq` stamps the cursor is position-independent: recovery = `try_load_state` + replay frames `> frontier_seq`, and replay is idempotent (LWW upserts), so every crash window — including state.json-renamed-but-fold-crashed — merely re-applies frames the snapshot already covers. No prefix hash, no stale-detection branch. Frame CRCs + segment sha256 footers still catch corruption (torn tails truncate, unreadable segments fail explicitly).
2. **No `segments[]` list in the manifest.** Segments are self-describing (header carries kind/min/max) and are discovered by directory scan — a manifest list could only diverge from the directory. `state.json.journal` holds `{frontier_seq, txn_frontier, tx_epoch_start, format_version}` only.
3. **Checkpoint = fold-to-base (interim `frontier_only` profile).** WP-1.2 ships the fold machinery with the degenerate profile as default: every checkpoint folds the whole journal into one base segment (`B<seq>.gseg`, kind=base, frames stamped at the fold frontier). This keeps the journal a complete standalone recovery source at every instant (I8) and preserves today's bounded-disk behavior; budget profiles (partial folds, retention floors) land in WP-1.3 and flip the default. Fold order (I7/I9): base segment durable → drop old journal files → reset active → snapshot files → `state.json` renamed last.
4. **Migration needs no prior snapshot.** The snapshot-first rule in §6 guards *folds* (which discard); sealing the legacy WAL as segment 0 is lossless (exact bytes, streamed sha256 + zstd, bounded memory), so migration runs unconditionally at first open. Read-only opens skip migration and read the legacy file in place. Also: no `WalMsg::Seal` message — threshold seals run inline on the writer thread after a batch fsync.
5. **Authenticated compacted events carry source proofs.** Schema-6 graph materializations and revision checkpoints retain signed source transactions so recovery and sync can verify their revision bindings. Those proofs add bytes that were not present in the original JSONL input, so the journal benchmark reports the original input size separately and measures compression against the complete authenticated compacted body.
6. **Authorization follows the fold boundary.** Pre-base history and detached revision-checkpoint sources are evaluated in their original frame order, then base materializations establish the graph state at the fold frontier, then post-base HISTORY and active frames are evaluated in frame order. A sealed segment's `HISTORY` kind alone does not mean it predates the latest base.
7. **Relational base replay preserves schema and marker lineage.** A verified base-segment origin may bootstrap an empty relational projection with that namespace's materialized current schema package, including a version greater than 1. No ancestry is inferred from the numeric version; ordinary history, active, legacy and live registration paths keep their initial-v1 and sequential-upgrade checks. An empty-mutation `RelationalRows` event with a non-empty `mutation_id` is replayed as an idempotency marker: namespace and mutation collision checks remain, the original schema version, payload hash, identity and affected-row count are retained, and only this marker skips the current schema-version check.

## 9. Proposed amendment: checkpoint reliability (NOT IN FORCE)

**Status:** Proposed 2026-12-23. Awaiting owner approval of this text. No engine code implements it.
**Risk (R8):** HIGH. **Complexity (R10):** C-3.
**Evidence:** [RCA--CHECKPOINT-FOLD-REOPEN-2026-12-23](../.brain/rca/RCA--CHECKPOINT-FOLD-REOPEN-2026-12-23.md).
**Security rules:** [peer-membership authorization ADR](adr/ADR--GENESISDB-PEER-MEMBERSHIP-AUTHORIZATION.md), section "Proposed amendment".

The owner approved the direction of all parts, D6 and D7 on 2026-12-23:

| Release | Parts |
|---|---|
| v0.2.11 | A (9.1), C (9.2), D (9.3), F (9.4), and `full` as the default profile (9.6) |
| v0.3.0 | B (9.5), together with split base segments |

Approval of the text for v0.2.11 is a separate step. The text for part B is a draft to review again before v0.3.0.

[ASSUMPTIONS]

1. A database is opened by one engine version at a time.
2. v0.2.11 must open databases from v0.2.9 and v0.2.10. Older engines need not open a database after v0.2.11 has changed it, but they must refuse it clearly.
3. The reader limits protect memory. They are not an integrity check, because the SHA-256 and CRC already are.

### 9.1 Exact number parsing (part A)

Event signatures are checked over re-serialized JSON, so parsing must not change any number. The engine must parse every `f64` in a journal event, proof or sync message to the exact value that was written (`serde_json` feature `float_roundtrip`).

This changes no stored bytes. Part A must not ship without 9.2, because failed checkpoints currently hide the segment-size defect.

### 9.2 Size check before publishing a segment (part C)

A sealed segment must never exceed the writer limit of **128 MiB uncompressed**, the same value as today's reader limit.

| Writer | When the result would exceed the limit |
|---|---|
| Fold to base | Stop building, publish nothing, and delete nothing. Log `JOURNAL_FOLD_SKIPPED: <needed> bytes exceeds <limit>`. Then write the snapshot, as the engine already does when a fold fails to write. `save_state` returns success, because the journal and the snapshot are both complete. |
| Seal active file | Split at frame boundaries into several history segments, each within the limit. |

Two more rules prevent silent loss:

- A fold must fail if any segment that it reads is unreadable. Today the scan skips that segment.
- A seal must not reset the active file unless every byte after the file header was copied as a valid frame. Today it drops the rest.

### 9.3 Reading existing large segments (part D)

| Build | Reader limit, uncompressed |
|---|---|
| 64-bit desktop and server | **2 GiB** |
| Mobile and 32-bit | 128 MiB (unchanged) |

- The limit applies to base, history and legacy segments. A legacy migration also seals a file of any size, so it can create the same problem.
- Memory use follows the actual segment: about its file size plus its uncompressed size. A database without a large segment uses no more memory than today.
- Above the limit, open fails with `JOURNAL_SEGMENT_TOO_LARGE: <file> declares <size>; limit <limit>`. It must not report `corrupt segment`.
- The 64 MiB membership preflight limit in 6.1 does not change. A database with a large segment can open for a single node but cannot join a cluster.

2 GiB is the value that was tested. Two databases that could not be opened (140.6 and 150.6 MiB) opened with every node present.

### 9.4 Refusing oversized commits (part F)

A frame payload may not exceed 64 MiB. Readers enforce this, but the writer does not. A larger commit is acknowledged, and the engine then discards it when it seals the active file.

- Check the serialized size **before** the append and before any change to memory or the projection. Above the limit, return `JOURNAL_FRAME_TOO_LARGE: <size>; limit 67108864`. The database stays usable.
- `bulk_add_nodes` and `bulk_add_edges` split a chunk that is too large and commit the parts separately. They already commit in chunks, so this does not weaken their guarantee.
- `execute_batch` and transactions are atomic, so they return the error.
- At open, a complete frame whose length exceeds the limit is an error, not a torn tail. The engine must not truncate it.

### 9.5 Source records and base format version 2 (part B, deferred to v0.3.0)

Today every folded node, edge and vector carries a full copy of its source transaction. Version 2 stores each source once and refers to it by hash.

```mermaid
flowchart LR
  subgraph V1["Base segment, format_version 1"]
    N1["Node n1 + copy of T"]
    N2["Node n2 + copy of T"]
    C1["Checkpoint of T + copy of T"]
  end
  subgraph V2["Base segment, format_version 2"]
    S["Source record T"]
    M1["Node n1 + sha256(T)"]
    M2["Node n2 + sha256(T)"]
    K["Checkpoint of T + sha256(T)"]
    M1 --> S
    M2 --> S
    K --> S
  end
  V1 -->|"next successful fold"| V2
```

**Format**

- Only base segments use `format_version = 2`. History segments and the active file stay at 1.
- A source record is a normal frame at the fold sequence. Its payload is the 7 bytes `GBSRC1\0`, followed by the source `SignedEvent` as JSON bytes.
- The record's identity is the SHA-256 of those JSON bytes. A later fold copies the bytes unchanged.
- All source records come before the first event frame.
- Events use V3 envelopes, which hold a hash where V2 holds a full proof. Magics: `GB-COMPACTED-BASE-EVENT-V3\0`, `GB-COMPACTED-MASTER-PROOF-V3\0` and `GB-COMPACTED-REVISION-CHECKPOINT-V3\0`.
- The 1 MiB envelope limit stays for V1, V2 and V3. A source record is limited only by the 64 MiB frame payload, so any transaction that can be committed can also be folded, subject to the segment limit.

**Reading**

- The reader builds the source table first. It never replays a source record or passes it to a caller as an event.
- A missing, duplicate or unreferenced source, or one placed after an event, fails with `JOURNAL_SOURCE_RECORD_INVALID`.
- V1 segments with V1 or V2 envelopes remain readable.

**Sync**

- A V3 envelope never leaves the database. The responder rebuilds and signs a self-contained V2 envelope for each event that it sends.
- If that exceeds a V2 or datagram limit, the responder reports `SYNC_BOOTSTRAP_REQUIRED` and sends no partial result.

**Downgrade**

- v0.2.10 rejects a version 2 segment at open with `JOURNAL_PREFLIGHT_FAILED: unsupported segment header`. Going back requires a backup made before the first fold.

### 9.6 What part B does not fix

Measured on `v0.2.10` with part A, real-valued vectors of 1,536 dimensions:

| Data | Journal before fold | Base after fold | Base with part B (projected) |
|---|---|---|---|
| 100 vectors, single inserts | 9.3 MB | 20.9 MB | 18.7 MB |
| 100 vectors, batches of 10 | 9.2 MB | 159.0 MB | 18.6 MB |
| 200 updates to the same 10 vectors | 18.7 MB | 21.3 MB | Not projected |

Part B removes the growth with batch size. It does not make a fold useful:

- **A fold does not save space for graph data in schema 6.** It keeps every source transaction forever, and adds the current state. Even repeated updates to the same nodes grow.
- **The fold limit is reached early.** At about 187 KB for each vector, 128 MiB holds about 700 vectors. `v0.2.9` held about 4,300. Above that, 9.2 skips every fold.

**Decision for v0.2.11 (D7):** use the `full` profile by default when storage is schema 6 and the caller sets no profile. A checkpoint then writes the snapshot and does not fold. Explicit `frontier_only`, `budget` and `compact()` keep their meaning.

| | Parts A, C, D, F and default `full` (chosen) | Parts A, B, C, D and F |
|---|---|---|
| Default checkpoint with large batches | Works, because it does not fold | Works |
| Explicit fold of a large batch | Fails or is skipped, data kept | Works up to the segment limit |
| Disk for 1,400 vectors | 75 MB sealed (measured) | The same, because the fold is skipped above about 700 vectors |
| v0.2.10 can open the database afterwards | Yes, if segments are within 128 MiB | No |
| New security-sensitive code | None | V3 envelopes, source table, sync conversion |
| Behaviour change | History is kept by default. The README and the journal history ADR must change. | None |

Part B moves to v0.3.0 together with split base segments and a rule for dropping old sources. The profile rule and its consequences are in section 7 of the [journal history ADR](adr/ADR--GENESISDB-JOURNAL-HISTORY.md).

An explicit fold of a batch above the 1 MiB proof limit still fails in v0.2.11 with `COMPACTION_PROOF_TOO_LARGE`, and that checkpoint writes no snapshot. The journal stays complete.

### 9.7 Acceptance checks

Checks for part B apply to v0.3.0.

| Check | Part |
|---|---|
| The RCA regression tests pass with the default profile. `folded_journal_grows_linearly_with_batch_size` needs a fold, so it moves to v0.3.0. | A, C, F |
| A database from v0.2.10 with a base segment opens without a profile: no new fold, same data after reopen | D7 |
| 1,024 vectors of 1,536 dimensions in one `bulk_add_nodes` call: all present after reopen, with and without a checkpoint | F |
| `execute_batch` above the frame limit: error, no node visible, next write succeeds | F |
| Fold above the limit: old journal unchanged, snapshot written, reopen returns every node | C |
| Kill during a slow checkpoint, then reopen: every node present | C |
| Databases that v0.2.9 and v0.2.10 left unopenable open, or fail with `JOURNAL_SEGMENT_TOO_LARGE` | D |
| Official v0.2.10 rejects a version 2 base with the documented error | B |
| Tampered, missing, duplicate and unreferenced source records are rejected | B |
| `gossip_membership_security_tests`, `journal_format_tests` and `wal_compaction_tests` pass with no assertion changed. Tests that expect a fold may set `frontier_only` explicitly. | All |

## CHANGELOG

| Version | Date | Summary |
|---|---|---|
| draft-7 (proposed) | 2026-12-23 | §9: checkpoint reliability amendment. Not in force until the owner approves it |
| draft-3 | 2026-10-16 | PR #239 security-proof compaction benchmark separates required proof overhead from segment compression ratio |
| draft-4 | 2026-10-16 | PR #239 preflight orders post-base HISTORY and active events after folded base materializations |
| draft-5 | 2026-10-19 | Bound membership authorization preflight by aggregate uncompressed payload bytes and record count before journal-wide accumulation; retain fail-closed context errors |
| draft-6 | 2026-11-07 | Define verified base-segment relational schema bootstrap and replay-only preservation of original idempotency marker fields |
| draft-2 | 2026-08-17 | §8 implementation deviations: seq-cursor supersedes prefix-hash; directory-scanned segments (no manifest list); interim fold-to-base checkpoint; lossless migration without prior snapshot |
| draft-1 | 2026-08-17 | Initial format spec elaborating accepted ADR--GENESISDB-JOURNAL-HISTORY |
