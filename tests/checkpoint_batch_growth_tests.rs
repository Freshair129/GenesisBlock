//! Regression tests for RCA--CHECKPOINT-FOLD-REOPEN-2026-12-23.
use genesis_block_native::{BatchInput, NodeInput, OpenOptions, Storage};
use serde_json::json;
use std::io::Write;
use std::path::Path;

fn open_with(path: &Path, retention: Option<&str>) -> Result<Storage, String> {
    Storage::open(OpenOptions {
        path: path.to_string_lossy().into_owned(),
        page_cache_mb: Some(16),
        read_only: Some(false),
        vector_dim: Some(4),
        retention: retention.map(str::to_string),
    })
    .map_err(|error| error.reason.to_string())
}

fn open(path: &Path) -> Result<Storage, String> {
    open_with(path, None)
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

/// `count` nodes of about 1 MB each.
fn large_nodes(count: usize) -> Vec<NodeInput> {
    (0..count)
        .map(|i| node(i, None, Some(json!({ "text": "x".repeat(1_000_000) }))))
        .collect()
}

// Cause 4: one commit larger than the 64 MiB frame limit was acknowledged and
// then discarded. It must be stored in full or refused.
#[test]
fn acknowledged_bulk_write_above_frame_limit_survives_reopen() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open(dir.path()).unwrap();
    db.bulk_add_nodes(large_nodes(40)).unwrap();
    drop(db);
    assert_eq!(open(dir.path()).expect("reopen").nodes.len(), 40);
}

#[test]
fn atomic_batch_above_frame_limit_is_refused_without_side_effects() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open(dir.path()).unwrap();
    let error = db
        .execute_batch(BatchInput {
            nodes: large_nodes(40),
            edges: vec![],
        })
        .expect_err("a batch above the frame limit must be refused")
        .reason
        .to_string();
    assert!(error.starts_with("JOURNAL_FRAME_TOO_LARGE"), "{error}");
    assert_eq!(db.nodes.len(), 0, "no node of the refused batch is visible");
    db.add_node(node(999, None, None))
        .expect("database stays usable");
    drop(db);
    assert_eq!(open(dir.path()).expect("reopen").nodes.len(), 1);
}

#[test]
fn open_refuses_and_keeps_a_complete_oversized_frame() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open(dir.path()).unwrap();
    db.add_node(node(1, None, None)).unwrap();
    drop(db);
    // What v0.2.10 left behind after a crash: a whole frame above the limit.
    let active = dir.path().join("wal/active.gwal");
    let payload = vec![b' '; 64 * 1024 * 1024 + 1];
    let seq = 1_000u64;
    let crc = crc32c::crc32c_append(crc32c::crc32c(&seq.to_le_bytes()), &payload);
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&active)
        .unwrap();
    file.write_all(&(payload.len() as u32).to_le_bytes())
        .unwrap();
    file.write_all(&seq.to_le_bytes()).unwrap();
    file.write_all(&crc.to_le_bytes()).unwrap();
    file.write_all(&payload).unwrap();
    drop(file);
    let before = std::fs::metadata(&active).unwrap().len();

    let error = open(dir.path())
        .err()
        .expect("open must not ignore the frame");
    assert!(error.contains("frame payload exceeds"), "{error}");
    assert_eq!(std::fs::metadata(&active).unwrap().len(), before);
}
