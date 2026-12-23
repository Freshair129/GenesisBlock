# RCA: Checkpoints that never complete, or leave a database that cannot be opened

## Status / Date

Four root causes. Causes 1 to 3 were each confirmed by changing one variable. Cause 4 was found later the same day and is confirmed by reproduction and code reading / 2026-12-23. No fix is implemented.
Line numbers are for `src/lib.rs` at `v0.2.10` unless stated.

## Summary

| Cause | Effect | `v0.2.9` | `v0.2.10` | `main` (`3565ee08`) |
|---|---|---|---|---|
| 1. JSON float parsing is not exact | Checkpoint always fails once real-valued data is stored. Data is kept, but the journal grows without limit. | Not affected | **Affected** | **Affected** |
| 2. Each folded event carries its whole source transaction | Checkpoint time and size explode with batch size | Not affected | **Affected** | **Affected** |
| 3. The fold writes segments that the reader refuses | **The database cannot be opened** | **Affected** | **Affected** | **Affected**, through cause 2 |

| 4. The writer does not check the 64 MiB frame limit | **An acknowledged batch is lost** | Same missing check, but frames are about 3 times smaller | **Affected** | **Affected** |

**Fix order matters.** Cause 1 currently hides cause 3: a failed checkpoint publishes no segment. With only cause 1
fixed, a store of 800 vectors (1,536 dimensions, single inserts) checkpointed successfully and then could not be opened.

## Symptoms

Linux x86_64, 4 cores, optimized build without LTO, default `frontier_only` retention.

- **Cause 1.** Five nodes with 4-dimension real-valued embeddings: `save_state` returns
  `SYNC_AUTH_REQUIRED: invalid signature or unauthorized event signer` on `v0.2.10` and `main`. It passes on `v0.2.9`
  and on `edb06f32`, the commit before #239. Node props with real numbers fail in the same way.
- **Cause 1 on the official v0.2.10 server.** Ten 1,536-dimension vectors over REST: the first shutdown checkpoint passes.
  The second and third log `final checkpoint failed`, and the process still exits 0. The official v0.2.9 server passes all three.
- **Cause 2.** One `bulk_add_nodes` call on `v0.2.10`, 4-dimension integer embeddings:

  | Nodes | Base segment, uncompressed | First checkpoint | Second checkpoint |
  |---|---|---|---|
  | 50 | 1.2 MiB | 0.24 s | 3.1 s |
  | 100 | 4.3 MiB | 0.9 to 1.5 s | 33 s |
  | 200 | 16.3 MiB | 3.5 s | Not finished in 50 s |
  | 400 | 63.1 MiB | 16.5 s | Not measured |
  | 600 | 140.9 MiB | 49 to 66 s | `COMPACTION_BASE_EVENT_PROOF_INVALID` |

  The commit before #239 wrote 1.1 MiB in 0.05 s for 600 nodes.
- **Cause 2 with real vectors.** Each embedded proof is also limited to 1 MiB. With cause 1 fixed, one batch of 20 vectors
  (1,536 dimensions) still fails with `COMPACTION_PROOF_TOO_LARGE`. A batch of 10 passes but writes 15 MiB. The commit before
  #239 passes with 40.
- **Cause 3.** After one successful checkpoint, reopening fails with `JOURNAL_PREFLIGHT_FAILED: corrupt segment`:

  | Build | Data | Base segment, uncompressed |
  |---|---|---|
  | `v0.2.9` | 4,700 vectors, 1,536 dimensions | 140.6 MiB |
  | `edb06f32` | 1,700 vectors, 1,536 dimensions | 150.6 MiB |
  | `v0.2.10` | 600 small nodes in one batch | 140.9 MiB |
  | `main` | 600 small nodes in one batch | 109 MB compressed |

  Closing the handle is enough to trigger this, because `Drop` calls `save_state`. The server also checkpoints on shutdown and hourly.

## Root causes

### 1. JSON float parsing is not exact

`Cargo.toml` uses `serde_json = "1.0"` without the `float_roundtrip` feature. Without it, parsing can return a neighbouring
`f64`. In a test of 1,000,000 random values, 10.5% changed after one write and read. With the feature, none changed.

`verify_raw_event_signature` (17998) does not verify the stored bytes. It parses the event, serializes it again with
`canonical_event_bytes` (2266), and verifies the signature over that text. One changed float invalidates the signature.

The defect was latent. #239 (`b463eb81`) exposed it by making every fold verify the whole journal in
`preflight_journal_authorization_in_source_order` (29823).

REST input passes the first checkpoint because its values were already parsed once, and a second pass does not change them.
The fold then writes vectors from the 32-bit arena, which creates new values, so the next checkpoint fails.

**Confirmed by:** `v0.2.10` with only `float_roundtrip` enabled passes. It also opened and checkpointed a store that unmodified
`v0.2.10` could not checkpoint. Existing data therefore recovers without migration.

### 2. Each folded event carries its whole source transaction

`bulk_add_nodes` commits up to 1,024 nodes as one transaction (`BULK_CHUNK`, 30059). On fold,
`sign_compacted_base_materialization` (15972) puts a full copy of that transaction in the signature of every node, edge and
vector. A batch of N nodes stores about N copies of N nodes.

Reading costs more. Preflight (19902) verifies the embedded transaction several times for each frame, and
`revision_transaction_binds_graph` (19002) searches all mutations once for each node. That is about N³ work. From 50 to 100
nodes, the second checkpoint took 10.6 times as long.

`encode_compacted_envelope` (1653) rejects a proof above 1 MiB, so a larger transaction can never fold.

The copies are redundant: the revision checkpoint (16045) already stores the same source transaction in the same base segment.

**Confirmed by:** `edb06f32` passes with 600, 1,000 and 3,000 nodes. `b463eb81`, its direct child on `main`, fails with 600.

### 3. The fold writes segments that the reader refuses

`read_segment_body` (4733) returns `None` when the uncompressed body exceeds 128 MiB. `write_segment` (4785) and
`journal_fold` (29570) have no such check. `journal_fold` publishes the segment, then deletes the older segments and resets
the active journal.

The limit came from `691db5c6` and is present in `v0.2.7` and later. Only `v0.2.9`, `v0.2.10` and `main` were tested.

The same gap explains the second-checkpoint error. `scan_journal_with_origin` (29714) skips an unreadable segment without
an error, so the fold finds no source proofs and reports `source event does not bind Node`.

**Confirmed by:** with only the limit raised to 2 GiB, the two unopenable databases (1,700 and 4,700 vectors) opened with every
node present. The files are intact, and "corrupt" is the wrong diagnosis.

`main` refuses to fold when uncompressed journal sources exceed about 66 MiB (`JOURNAL_AUTH_PREFLIGHT_LIMIT`). That stops
the 4,000-vector case from becoming unopenable, but such a store never folds. It does not check the size of the fold output,
so cause 2 still breaks it.

### 4. The writer does not check the frame limit

`encode_frame` (4664) writes a payload of any size. `walk_frames` (4683) stops at a payload above 64 MiB. After an append,
`journal_seal_active` (29522) seals an active file above 64 MiB. It copies only the frames that `walk_frames` accepts, then
resets the file. The large frame is discarded after the caller received success. Before a seal, `journal_truncate_torn_active`
(29352) would cut the same frame at open as a torn tail.

One 1,536-dimension vector takes about 92 KB in v0.2.10, because the signed transaction holds the embedding three times. The
limit is therefore reached at about 727 vectors, below `BULK_CHUNK` (1,024). `v0.2.9` takes about 31 KB.

**Reproduced:** 1,024 vectors in one `bulk_add_nodes` call returned success. After reopen, `v0.2.9` had 1,024 nodes, `v0.2.10`
had 0 and `main` had 0. With 720 vectors the frame stayed in the active file, and with 735 it was discarded.

The lost data is not in the journal, so it cannot be recovered from the database.

## Why detection failed

- No test writes one commit larger than 64 MiB, and none compares the writer limits with the reader limits.

- Test embeddings use values such as `1.0`, `0.5` and `0.1`, which survive the round trip.
- No test checkpoints a large batch twice and reopens it, and no test writes a base segment above 128 MiB.
- #239 recorded proof overhead in its compaction benchmark, but not how that overhead grows with batch size.
- The server logs a failed shutdown checkpoint and exits 0, and `Drop` discards the error.

## Fix options

The owner approved the direction of 1, 2, 3a and 3b on 2026-12-23. The detailed text is proposed in section 9 of the journal
format spec and is not approved yet. Option 4 is new.

| Cause | Option | Risk (R8) | Notes |
|---|---|---|---|
| 1 | Enable `float_roundtrip` in `serde_json` | MEDIUM | One line. No format change. Must not ship without the cause 3 fix. Measure parse cost. |
| 2 | Store each source transaction once in the base segment and reference it by hash | HIGH | Must also replace the 1 MiB limit for stored source transactions. Security-sensitive, and older builds could not read the new segments. |
| 3a | Check the size before publishing. If it is too large, keep the existing journal. | MEDIUM | Prevents new unopenable databases. A store above the limit stops folding. |
| 3b | Let the reader open existing base segments above 128 MiB, up to a higher limit | MEDIUM | Recovers existing databases. Needs a memory limit decision. |
| 3c | Split a large base into several segments | HIGH | Removes the size ceiling. Changes the journal format. |
| 4 | Check the size before acknowledging. Bulk calls split, atomic calls return an error. | MEDIUM | No format change. |

## Workaround

For cause 4, keep each batch small: 500 vectors or fewer at 1,536 dimensions. `full` retention does not prevent it. The nodes
survive a completed checkpoint through the snapshot, but a crash before that loses them.

Set `GENESIS_RETENTION=full` before loading data. On `v0.2.10`, 1,700 vectors with 1,536 dimensions then checkpointed twice and
reopened. Full history is kept, so disk use grows. This does not repair a database that already fails to open.

## Prevention

Add the tests below with the fix. They are not added to `tests/` yet because they fail on `main`.

| Test | `v0.2.9` | `v0.2.10` | `main` |
|---|---|---|---|
| `real_valued_embeddings_checkpoint_and_reopen` | Pass | Fail | Fail |
| `real_valued_props_checkpoint_and_reopen` | Pass | Fail | Fail |
| `folded_journal_grows_linearly_with_batch_size` | Pass | Fail | Fail |
| `bulk_600_nodes_checkpoint_twice_and_reopen` | Pass | Fail | Fail |
| `database_reopens_after_checkpoint_of_more_than_128_mib` | Fail | Fail | Pass |
| `acknowledged_bulk_write_above_frame_limit_survives_reopen` | Pass | Fail | Fail |

## Not verified

- Recovery of a database broken by cause 2. The limit experiment covered databases broken by large vector data only.
- `v0.2.7`, `v0.2.8`, Windows, macOS and mobile builds.
- `execute_batch` called directly. `bulk_add_nodes` uses it, and a 100-edge batch showed the same growth.
- Peer sync. It uses the same signature check, so cause 1 may also reject events between peers.

## Appendix: regression tests

Intended path: `tests/checkpoint_batch_growth_tests.rs`.

```rust
//! Regression tests for RCA--CHECKPOINT-FOLD-REOPEN-2026-12-23.
use genesis_block_native::{NodeInput, OpenOptions, Storage};
use serde_json::json;
use std::path::Path;

fn open(path: &Path) -> Result<Storage, String> {
    Storage::open(OpenOptions {
        path: path.to_string_lossy().into_owned(),
        page_cache_mb: Some(16),
        read_only: Some(false),
        vector_dim: Some(4),
        retention: None,
    })
    .map_err(|error| error.reason.to_string())
}

fn node(i: usize, embedding: Option<Vec<f64>>, props: Option<serde_json::Value>) -> NodeInput {
    NodeInput {
        id: Some(format!("n{i}")),
        labels: vec![],
        props,
        embedding,
        lang: None,
        valid_from: None,
        caused_by: None,
        ttl: None,
        collection: None,
    }
}

/// Checkpoint twice, close, reopen, and return the node count.
fn checkpoint_twice_and_reopen(nodes: Vec<NodeInput>) -> usize {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open(dir.path()).unwrap();
    db.bulk_add_nodes(nodes).unwrap();
    db.flush_index();
    db.save_state().expect("first checkpoint");
    db.save_state().expect("second checkpoint");
    drop(db);
    let count = open(dir.path()).expect("reopen").nodes.len();
    count
}

/// Uncompressed bytes of the base segment after one checkpoint.
fn folded_body_bytes(batch: usize) -> u64 {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open(dir.path()).unwrap();
    db.bulk_add_nodes((0..batch).map(|i| node(i, None, None)).collect())
        .unwrap();
    db.save_state().unwrap();
    let segment = std::fs::read_dir(dir.path().join("journal"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.file_name().unwrap().to_string_lossy().starts_with('B'))
        .expect("base segment");
    let bytes = std::fs::read(segment).unwrap();
    let footer = bytes.len() - 44;
    u64::from_le_bytes(bytes[footer + 32..footer + 40].try_into().unwrap())
}

// Cause 1: a value that changes when serde_json writes and reads it.
#[test]
fn real_valued_embeddings_checkpoint_and_reopen() {
    let nodes = (0..8)
        .map(|i| {
            let x = i as f64 + 1.0;
            node(i, Some(vec![x.sin(), x.cos(), x.sqrt(), x.ln()]), None)
        })
        .collect();
    assert_eq!(checkpoint_twice_and_reopen(nodes), 8);
}

#[test]
fn real_valued_props_checkpoint_and_reopen() {
    let nodes = (0..64)
        .map(|i| node(i, None, Some(json!({ "score": (i as f64 + 1.0).sin() }))))
        .collect();
    assert_eq!(checkpoint_twice_and_reopen(nodes), 64);
}

// Cause 2: each folded event carries its whole source transaction.
#[test]
fn folded_journal_grows_linearly_with_batch_size() {
    let (small, large) = (folded_body_bytes(25), folded_body_bytes(100));
    assert!(
        large <= small * 6,
        "4x the nodes produced {small} -> {large} bytes"
    );
}

#[test]
fn bulk_600_nodes_checkpoint_twice_and_reopen() {
    let nodes = (0..600)
        .map(|i| node(i, Some(vec![i as f64, 1.0, 2.0, 3.0]), None))
        .collect();
    assert_eq!(checkpoint_twice_and_reopen(nodes), 600);
}

// Cause 3: the fold writes a segment larger than the reader accepts. The
// checkpoint may succeed or fail, but the database must reopen.
#[test]
fn database_reopens_after_checkpoint_of_more_than_128_mib() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open(dir.path()).unwrap();
    for i in 0..400 {
        db.add_node(node(i, None, Some(json!({ "text": "x".repeat(400_000) }))))
            .unwrap();
    }
    let _ = db.save_state();
    drop(db);
    assert_eq!(open(dir.path()).expect("reopen").nodes.len(), 400);
}

// Cause 4: one commit larger than the 64 MiB frame limit was acknowledged and
// then discarded. It must be stored in full or refused.
#[test]
fn acknowledged_bulk_write_above_frame_limit_survives_reopen() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open(dir.path()).unwrap();
    let nodes = (0..40)
        .map(|i| node(i, None, Some(json!({ "text": "x".repeat(1_000_000) }))))
        .collect();
    db.bulk_add_nodes(nodes).unwrap();
    drop(db);
    assert_eq!(open(dir.path()).expect("reopen").nodes.len(), 40);
}
```
