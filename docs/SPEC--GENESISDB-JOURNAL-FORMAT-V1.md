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
8. **A fold over a size limit is skipped, not fatal.** A checkpoint keeps the journal unfolded and still writes the snapshot and cursor when a source proof exceeds 1 MiB, or when the journal before or after the fold exceeds the authorization budget (100,000 events or 64 MiB). An explicit `compact()` returns the error. Any other build failure, including an invalid signature, still aborts the checkpoint. See `RCA--COMPACTION-PROOF-QUADRATIC`.

## CHANGELOG

| Version | Date | Summary |
|---|---|---|
| draft-3 | 2026-10-16 | PR #239 security-proof compaction benchmark separates required proof overhead from segment compression ratio |
| draft-4 | 2026-10-16 | PR #239 preflight orders post-base HISTORY and active events after folded base materializations |
| draft-5 | 2026-10-19 | Bound membership authorization preflight by aggregate uncompressed payload bytes and record count before journal-wide accumulation; retain fail-closed context errors |
| draft-6 | 2026-11-07 | Define verified base-segment relational schema bootstrap and replay-only preservation of original idempotency marker fields |
| draft-7 | 2026-12-26 | Checkpoint skips a fold that exceeds a size limit and still writes the snapshot |
| draft-2 | 2026-08-17 | §8 implementation deviations: seq-cursor supersedes prefix-hash; directory-scanned segments (no manifest list); interim fold-to-base checkpoint; lossless migration without prior snapshot |
| draft-1 | 2026-08-17 | Initial format spec elaborating accepted ADR--GENESISDB-JOURNAL-HISTORY |
