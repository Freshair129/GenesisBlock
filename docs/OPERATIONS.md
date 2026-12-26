---
status: current
---

# GenesisBlockDB — Operations Runbook

Operational guidance for running the REST server (`genesis-db-server`) or an
embedded (NAPI) instance in production. Pairs with `SECURITY.md` (vulnerability
policy) and `CHANGELOG.md`.

## On-disk layout

Everything lives under the database path (`OpenOptions.path`):

| File / pattern        | Contents                                                        |
| --------------------- | --------------------------------------------------------------- |
| `genesis-graph.wal`   | Write-ahead log (append-mostly; compacted into the live state). |
| `state.json`          | Snapshot manifest: nodes, edges, collection manifest, clocks.   |
| `vec_<name>.bin`      | Per-collection vector arena (one per collection).               |
| `meta_<name>.bin`     | Per-collection vector metadata.                                 |
| `fvec_<name>.bin`     | Exact-f32 rerank sidecar (only for quantized rerank collections).|
| `identity.bin`        | ed25519 swarm signing key. **Secret — back up securely.**       |
| `consensus-votes.jsonl` | Durable anti-equivocation vote locks. Keep it with the database backup. |
| `consensus-commits.jsonl` | Prepared and completed consensus commit receipts. Keep it with the database backup. |

Consensus ledgers are append-only and are not silently pruned. Each ledger is
bounded to 64 MiB, 100,000 records, and 4 KiB per record. At the bound, voting or
new consensus commits fail closed with a `*_LEDGER_LIMIT` error; operators must
plan a database migration before reaching it. Keep both ledgers with `identity.bin`
and the WAL because they preserve anti-equivocation and commit idempotency across
restarts.

## Keyless server and the `Host` header

Without `GENESIS_API_KEY` the server answers only when `Host` (and the URI
authority) names `localhost` or a loopback address, with or without a port.
Anything else gets 403, `/metrics` included. If you reach a loopback server
through another name (a reverse proxy, a hosts-file alias, a tunnel), set
`GENESIS_API_KEY`.

## Journal growth and retention

Since v0.2.11, schema 6 databases use the `full` retention profile when no
profile is set. A checkpoint writes the snapshot and does not fold the journal,
so the journal grows with every write. Replaced vectors also stay in memory.

- Choose a profile with `GENESIS_RETENTION` (standalone server) or
  `OpenOptions.retention` (embedded): `full`, `frontier_only` or
  `budget:<bytes>`.
- A fold on schema 6 keeps every source transaction, so it does not shrink graph
  data. A fold whose result would exceed 128 MiB is skipped and logs
  `JOURNAL_FOLD_SKIPPED`. The data stays in the journal.
- One commit is limited to 64 MiB. Larger atomic calls return
  `JOURNAL_FRAME_TOO_LARGE`; bulk calls split automatically.
- The C ABI cannot select a profile yet.

## Upgrading from v0.2.9 or v0.2.10

Back up the database directory first, then start v0.2.11 on it. No migration
step is needed.

- Checked on Linux with databases written by the official v0.2.9 and v0.2.10
  servers (100 nodes), and with one that v0.2.9 could no longer open
  (`corrupt segment`, 4,700 vectors): all nodes and the test edge were present.
- `tests/upgrade_v0_2_11_tests.rs` repeats the upgrade on every test run, with
  small databases written by the official Linux v0.2.9 and v0.2.10 servers: 40
  nodes, 20 edges (one retracted), one superseded node, one vector query and a
  relational table with an update and a delete. The database is then written to
  and reopened twice. It does not cover large or damaged databases.
- A database that v0.2.10 left unopenable after a large batch has not been
  tried.
- A batch that v0.2.10 acknowledged and then discarded is not in the database.
  Load it again.

## Damaged journal tail

After a crash or power loss the last write in `wal/active.gwal` can be
incomplete.

- **Zero fill, or an unfinished last frame:** the engine copies the removed
  bytes to `wal/active.gwal.torn-<offset>`, logs `JOURNAL_TAIL_TRUNCATED` and
  opens. Check that your latest writes are present. Keep the copy until you
  have.
- **Any other damage** (a complete frame with a bad checksum, an impossible
  length, or a valid frame after the damage): open fails with
  `JOURNAL_PREFLIGHT_FAILED` naming the offset, and nothing is changed. Keep a
  copy of the directory and restore from a backup.

## Backup

The database is durable via the WAL, but a consistent backup should capture a
quiesced snapshot:

1. Trigger a snapshot so the WAL is compacted into `state.json` (the embedded
   API exposes `save_state()`; the WAL is also replayed on next open).
2. Copy the **entire database directory** (all files above). The set is
   self-consistent only when copied together — prefer a filesystem snapshot
   (LVM/ZFS/VSS) or copy while the process is stopped.
3. Store `identity.bin` with the same protection as any private key. Losing it
   changes the node's swarm identity; leaking it lets an attacker sign events as
   this node.

## Restore

1. Stop the server.
2. Restore the full directory to the database path.
3. Start the server. On open, the engine replays `genesis-graph.wal` on top of
   `state.json` and rebuilds every collection's HNSW index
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
  backup (see Restore), start. Because the WAL is append-only, a backup taken
  before the bad window plus replay recovers to a consistent point.

## Rollback / alert triggers

- Readiness (`/v1/status`) returns `503` for longer than an index rebuild should
  take.
- Error rate on `/v1/*` rises after a deploy.
- `index_lag()` grows without bound (indexing thread stalled).
- Disk usage on the database path approaches capacity (WAL + arenas).
