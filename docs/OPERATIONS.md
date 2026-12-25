---
status: current
---

# GenesisBlockDB — Operations Runbook

Operational guidance for running the REST server (`genesis-db-server`) or an
embedded (NAPI) instance in production. Pairs with `SECURITY.md` (vulnerability
policy) and `CHANGELOG.md`.

## On-disk layout

Everything lives under the database path (`OpenOptions.path`):

| File / pattern                  | Contents |
| ------------------------------- | -------- |
| `wal/active.gwal`               | Active journal file: framed, uncompressed, signed events. New mutations are appended here. |
| `journal/J<seq>.gseg`           | Sealed history segment (LZ4). Written when the active file exceeds the seal threshold (64 MiB; with `budget:<N>` retention, N/4 clamped to 64 KiB–64 MiB). `J000000000000.gseg` can also be the migrated legacy WAL. |
| `journal/B<seq>.gseg`           | Base segment (LZ4): the live state as of journal frame `<seq>`, written when the journal is folded. A fold removes the other segments and resets the active file. |
| `state.json`                    | Snapshot manifest: collection definitions, clocks, tombstones, journal cursor, and size and SHA-256 of the snapshot files. Written by a checkpoint. |
| `nodes.bin`                     | Node snapshot. |
| `edges.bin`                     | Edge snapshot. |
| `edges_retired.bin`             | Retired-edge snapshot, used by time-travel adjacency. |
| `projection.sqlite`             | Engine-owned SQLite projection (properties, labels, edge versions, application tables). Never write to it directly. |
| `projection.sqlite-wal`, `-shm` | SQLite sidecars; only while the database is open or after an unclean stop. |
| `vec_<name>.bin`                | Per-collection vector arena (one per collection). |
| `meta_<name>.bin`               | Per-collection vector metadata. |
| `fvec_<name>.bin`               | Exact-f32 rerank sidecar (only for quantized rerank collections). |
| `bqmean_<name>.bin`             | Binary-quantization centering vector (only when the collection has one). |
| `sq8scale_<name>.bin`           | Calibrated SQ8 scale and bias (only when the collection is calibrated). |
| `vector.bin`, `meta.bin`        | Legacy single-space vector files from before multi-collection; still read, no longer written. |
| `identity.bin`                  | ed25519 swarm signing key. **Secret — back up securely.** |
| `consensus-votes.jsonl`         | Durable anti-equivocation vote locks (only when consensus is used). Keep it with the database backup. |
| `consensus-commits.jsonl`       | Prepared and completed consensus commit receipts (only when consensus is used). Keep it with the database backup. |
| `genesis.lock`                  | Empty lock file; an exclusive lock on it allows only one process to open the database. |
| `schema6_migration.json`        | Marker present only during an explicit schema 5 → 6 migration. |
| `genesis-graph.wal`             | Legacy pre-journal write-ahead log. The first writable open migrates it into `journal/J000000000000.gseg` and removes it. |

During checkpoints, projection rebuilds, and segment writes you can also see
short-lived `temp_save/`, `projection-rebuild-<uuid>.sqlite`, and `*.tmp`
entries.

The `OpenOptions.retention` profile (`GENESIS_RETENTION` for the REST server)
controls folding: `frontier_only` (default) folds at every checkpoint, `full`
does not fold at checkpoints, and `budget:<bytes>` folds once sealed history
exceeds the budget.

Consensus ledgers are append-only and are not silently pruned. Each ledger is
bounded to 64 MiB, 100,000 records, and 4 KiB per record. At the bound, voting or
new consensus commits fail closed with a `*_LEDGER_LIMIT` error; operators must
plan a database migration before reaching it. Keep both ledgers with `identity.bin`
and the journal (`wal/`, `journal/`) because they preserve anti-equivocation and commit idempotency across
restarts.

## Backup

### Supported path: `export_backup` (embedded Rust API)

```rust
let info = storage.export_backup(BackupExportRequest { destination })?;
// Record info.sha256 somewhere separate from the bundle.
```

`export_backup` holds the commit lock, flushes the index, takes a checkpoint,
and writes one bundle file at a single stable frontier. It returns a
`BackupBundleInfo` that includes the bundle's `sha256`. It needs a writable
handle, and `destination` must not exist yet and must be outside the database
directory; give it as an absolute path, because a bare file name fails. Its
checkpoint can fold the journal (always under the default `frontier_only`,
under `budget:<bytes>` once over budget), which discards transaction-time
history.

The bundle contains `identity.bin`. Protect it like a private key.

> **Known limitations in this version.** `export_backup` and `save_state` fail
> in the cases below. The journal stays intact and the database still opens, but
> no snapshot or bundle is written, so check their result.
>
> - `SYNC_AUTH_REQUIRED` under the default retention, when stored embeddings
>   carry full floating-point precision, as normalized vectors from a model do.
>   Eight nodes are enough. Under `full` the export succeeds, but
>   `restore_backup` then rejects the bundle with `BACKUP_AUTH_REQUIRED`.
> - `COMPACTION_PROOF_TOO_LARGE` under the default retention, for example after
>   one bulk insert of 10,000 nodes.
> - `JOURNAL_AUTH_PREFLIGHT_LIMIT` when a checkpoint has to fold more than
>   100,000 events or 64 MiB of event payload.
>
> **Restore size limit.** `restore_backup` rejects a bundle whose journal holds
> more than 100,000 events or more than 64 MiB of event payload. A checkpoint
> that does not fold (`full` retention) does not check this at export.
>
> Test-restore every bundle. If export or the test restore fails, use the
> directory copy below. `open_with_membership` applies the same size limit
> (`RECOVERY_AUTH_REQUIRED`), so the copy does not get a multi-member database
> past it.

### REST server, Node addon, C ABI: stop and copy the directory

The REST server has **no backup route yet** (planned in release train R3; see
the [production-readiness roadmap](superpowers/specs/2026-12-25-production-readiness-roadmap.md)).
`export_backup` is also not exposed by the Node addon or the C ABI.

1. Stop the process. On SIGTERM or Ctrl-C the REST server takes a checkpoint
   before it exits.
2. Copy the **entire database directory**, including `wal/` and `journal/`. The
   files are only self-consistent when copied together.
3. Protect the copy: it contains `identity.bin`. Losing that key changes the
   node's swarm identity; leaking it lets an attacker sign events as this node.

## Restore

### From an `export_backup` bundle

```rust
let info = Storage::restore_backup(BackupRestoreRequest {
    bundle_path,
    target_root,
    expected_sha256,
})?;
```

- Take `expected_sha256` from a trusted channel: the value you recorded at
  export, stored apart from the bundle. Do not compute it from the bundle you
  are about to restore, because that only proves the file matches itself.
- `target_root` must be an absolute path that does not exist yet, in a
  directory that does. The engine verifies the bundle in a staging directory
  and renames it to `target_root` only after verification succeeds.
- If the bundle contains events signed by other cluster members, use
  `restore_backup_with_membership` with your operator-pinned peer roster.
- The size limit above applies.

Then open the database at `target_root`. If you restored with
`restore_backup_with_membership`, open it with `Storage::open_with_membership`
and the same roster (the bundle does not contain it); `Storage::open`, and
therefore the REST server, cannot supply one.

### From a directory copy

1. Stop the server.
2. Put the full copy at the database path, or at a new path. Do not copy over an
   existing database directory: leftover journal segments would be read too.
   Rename the old directory aside and keep it until the restored database is
   verified, because it holds later writes and `identity.bin`.
3. Start the server (a database with other members' events needs
   `open_with_membership` and its roster, as above). On open, the engine loads
   the snapshot, replays the newer journal frames, and rebuilds every collection's HNSW index
   (`rehydrate_hnsw_index`). First open after a large restore may take time
   while indexes rebuild — vectors are searchable once rehydrate completes.

## Health checks

- `GET /v1/status` — engine liveness; returns `503` while the index is
  rebuilding (`is_rebuilding`). Use this as the readiness probe so traffic is
  held off during rebuilds.
- `GET /v1/swarm/status` — peer id and swarm state.
- Embedded: `index_lag()` reports vectors staged but not yet inserted into HNSW
  (async indexing backlog). Non-zero means recent writes are not yet searchable;
  `flush_index()` drains it (read-your-write).

## Networking note (swarm gossip)

The gossip/discovery layer binds **UDP `0.0.0.0:30001`** and broadcasts to
`255.255.255.255:30001`. Two consequences for production:

- Only one gossip-enabled instance per host can hold the fixed discovery port;
  the bind now fails gracefully (logged, task exits) rather than panicking.
- On a shared LAN, multiple GenesisBlock instances will discover and CRDT-sync
  with each other over this port. Isolate instances at the network layer
  (separate subnet / firewall UDP 30001) unless cross-instance sync is intended.
- Each node retains at most 256 discovered peers. Peers idle for 60 seconds and
  pending sync requests older than 60 seconds are pruned on 15-second sweeps
  (and before heartbeat admission). Retries reuse the request nonce and are
  limited to once per peer per second without extending the original expiry.
  These limits bound state growth; they do not authenticate peer enrollment or
  make discovered peers trusted consensus members. Enforced ACL mode also
  rejects the actor-less hourly pruning/meta-graph task with
  `ACCESS_CONTEXT_REQUIRED`; the task logs the rejection and leaves records for
  a future scoped maintenance path.

## Rollback

This engine is append-mostly and bitemporal — prefer rolling *forward*:

- **Bad data write:** nodes evolve by `supersede_node` and edges soft-delete via
  `retract_edge` (bitemporal). Time-travel (`as_of`) still sees prior state; you
  rarely need a file-level rollback for a data mistake.
- **Bad deploy / corruption:** stop the server, restore the last good directory
  backup (see Restore), start. The database returns to the state at the time of
  that backup; later writes are not in it, so rename the old directory aside and
  keep it until the restore is verified.

## Rollback / alert triggers

- Readiness (`/v1/status`) returns `503` for longer than an index rebuild should
  take.
- Error rate on `/v1/*` rises after a deploy.
- `index_lag()` grows without bound (indexing thread stalled).
- Disk usage on the database path approaches capacity (`wal/`, `journal/`,
  vector arenas, `projection.sqlite`).
