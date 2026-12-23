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

fn segments(path: &Path, prefix: char) -> Vec<std::path::PathBuf> {
    let mut found: Vec<_> = std::fs::read_dir(path.join("journal"))
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| p.extension().is_some_and(|e| e == "gseg"))
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix))
        .collect();
    found.sort();
    found
}

/// Uncompressed body length recorded in a segment footer.
fn body_len(segment: &Path) -> u64 {
    let bytes = std::fs::read(segment).unwrap();
    let footer = bytes.len() - 44;
    u64::from_le_bytes(bytes[footer + 32..footer + 40].try_into().unwrap())
}

const SEGMENT_LIMIT: u64 = 128 * 1024 * 1024;

#[test]
fn seal_splits_an_active_file_larger_than_one_segment() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open_with(dir.path(), Some("full")).unwrap();
    db.add_node(node(1, None, None)).unwrap();
    drop(db);
    // Grow the active file past one segment: copy its signed frame with JSON
    // padding, which does not change what was signed.
    let active = dir.path().join("wal/active.gwal");
    let bytes = std::fs::read(&active).unwrap();
    let (mut offset, mut last_seq, mut payload) = (14, 0, Vec::new());
    while offset + 16 <= bytes.len() {
        let len = u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        last_seq = u64::from_le_bytes(bytes[offset + 4..offset + 12].try_into().unwrap());
        payload = bytes[offset + 16..offset + 16 + len].to_vec();
        offset += 16 + len;
    }
    assert!(last_seq > 0, "the active file holds the node frame");
    payload.resize(50 * 1024 * 1024, b' ');
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&active)
        .unwrap();
    for seq in (last_seq + 1)..=(last_seq + 3) {
        let crc = crc32c::crc32c_append(crc32c::crc32c(&seq.to_le_bytes()), &payload);
        file.write_all(&(payload.len() as u32).to_le_bytes())
            .unwrap();
        file.write_all(&seq.to_le_bytes()).unwrap();
        file.write_all(&crc.to_le_bytes()).unwrap();
        file.write_all(&payload).unwrap();
    }
    drop(file);

    let db = open_with(dir.path(), Some("full")).unwrap();
    db.add_node(node(2, None, None)).unwrap();
    drop(db);

    let history = segments(dir.path(), 'J');
    assert!(history.len() >= 2, "expected a split, got {history:?}");
    for segment in &history {
        assert!(body_len(segment) <= SEGMENT_LIMIT, "{segment:?}");
    }
    let db = open_with(dir.path(), Some("full")).expect("reopen");
    assert_eq!(db.nodes.len(), 2);
}

#[test]
fn seal_keeps_the_active_file_when_a_frame_cannot_be_copied() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open_with(dir.path(), Some("budget:262144")).unwrap();
    db.add_node(node(1, None, None)).unwrap();
    let active = dir.path().join("wal/active.gwal");
    std::fs::OpenOptions::new()
        .append(true)
        .open(&active)
        .unwrap()
        .write_all(&[0xAB; 100])
        .unwrap();
    let before = std::fs::metadata(&active).unwrap().len();
    // Above the 64 KiB seal threshold of this profile, so a seal is attempted.
    db.add_node(node(2, None, Some(json!({ "text": "x".repeat(100_000) }))))
        .unwrap();
    assert!(std::fs::metadata(&active).unwrap().len() > before);
    assert!(segments(dir.path(), 'J').is_empty());
    std::mem::forget(db); // drop would checkpoint and rewrite the journal
}

fn open_wide(path: &Path, retention: Option<&str>) -> Storage {
    Storage::open(OpenOptions {
        path: path.to_string_lossy().into_owned(),
        page_cache_mb: Some(16),
        read_only: Some(false),
        vector_dim: Some(1536),
        retention: retention.map(str::to_string),
    })
    .expect("open")
}

#[test]
fn fold_above_segment_limit_keeps_the_old_journal() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open_wide(dir.path(), Some("full"));
    // Every folded vector carries a copy of its batch's proof, so the base
    // grows with the square of the batch size.
    for batch in 0..10 {
        db.execute_batch(BatchInput {
            nodes: (0..10)
                .map(|i| {
                    let embedding = (0..1536)
                        .map(|j| ((batch * 100_000 + i * 2_000 + j) as f64 + 1.0).sin())
                        .collect();
                    node(batch * 10 + i, Some(embedding), None)
                })
                .collect(),
            edges: vec![],
        })
        .unwrap();
    }
    drop(db);

    let db = open_wide(dir.path(), Some("frontier_only"));
    db.save_state().expect("the snapshot is still written");
    assert_eq!(db.history_horizon(), 0, "nothing was folded away");
    assert!(segments(dir.path(), 'B').is_empty());
    drop(db);
    let db = open_wide(dir.path(), None);
    assert_eq!(db.nodes.len(), 100);
}

#[test]
fn fold_fails_when_a_history_segment_is_unreadable() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open_with(dir.path(), Some("budget:1048576")).unwrap();
    for i in 0..3 {
        db.add_node(node(i, None, Some(json!({ "text": "x".repeat(100_000) }))))
            .unwrap();
    }
    let history = segments(dir.path(), 'J');
    let damaged = history.first().expect("a sealed history segment");
    let mut bytes = std::fs::read(damaged).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0xFF;
    std::fs::write(damaged, &bytes).unwrap();

    assert!(
        db.compact().is_err(),
        "a fold must not drop an unread segment"
    );
    assert!(damaged.exists());
    std::mem::forget(db);
}

/// Fold twice, close, reopen, and return the node count. The profile is
/// explicit so that these tests keep folding whatever the default is.
fn fold_twice_and_reopen(nodes: Vec<NodeInput>) -> usize {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open_with(dir.path(), Some("frontier_only")).unwrap();
    db.bulk_add_nodes(nodes).unwrap();
    db.flush_index();
    db.save_state().expect("first checkpoint");
    db.save_state().expect("second checkpoint");
    drop(db);
    let count = open(dir.path()).expect("reopen").nodes.len();
    count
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
    assert_eq!(fold_twice_and_reopen(nodes), 8);
}

#[test]
fn real_valued_props_checkpoint_and_reopen() {
    let nodes = (0..64)
        .map(|i| node(i, None, Some(json!({ "score": (i as f64 + 1.0).sin() }))))
        .collect();
    assert_eq!(fold_twice_and_reopen(nodes), 64);
}

/// Rewrite the only segment so that it declares a body of `declared` bytes,
/// keeping its header checksum valid.
fn declare_body_len(segment: &Path, declared: u64) {
    let mut bytes = std::fs::read(segment).unwrap();
    let footer = bytes.len() - 44;
    bytes[footer + 32..footer + 40].copy_from_slice(&declared.to_le_bytes());
    let mut crc_input = bytes[..28].to_vec();
    crc_input.extend_from_slice(&bytes[footer..footer + 40]);
    let crc = crc32c::crc32c(&crc_input);
    bytes[footer + 40..].copy_from_slice(&crc.to_le_bytes());
    std::fs::write(segment, bytes).unwrap();
}

// Cause 3: an older engine published segments above its own reader limit.
#[cfg(target_pointer_width = "64")]
#[test]
fn segment_above_128_mib_from_an_older_engine_still_opens() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open_with(dir.path(), Some("frontier_only")).unwrap();
    db.add_node(node(1, None, None)).unwrap();
    db.save_state().unwrap();
    drop(db);
    // Grow the base past 128 MiB by padding its frames with JSON whitespace.
    let base = segments(dir.path(), 'B').pop().unwrap();
    let bytes = std::fs::read(&base).unwrap();
    let footer = bytes.len() - 44;
    let mut body = Vec::new();
    std::io::Read::read_to_end(
        &mut lz4_flex::frame::FrameDecoder::new(&bytes[28..footer]),
        &mut body,
    )
    .unwrap();
    let mut grown = Vec::new();
    let mut offset = 0;
    while offset < body.len() {
        let len = u32::from_le_bytes(body[offset..offset + 4].try_into().unwrap()) as usize;
        let seq = u64::from_le_bytes(body[offset + 4..offset + 12].try_into().unwrap());
        let mut payload = body[offset + 16..offset + 16 + len].to_vec();
        if offset == 0 {
            payload.resize(50 * 1024 * 1024, b' ');
        }
        for _ in 0..if offset == 0 { 3 } else { 1 } {
            let crc = crc32c::crc32c_append(crc32c::crc32c(&seq.to_le_bytes()), &payload);
            grown.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            grown.extend_from_slice(&seq.to_le_bytes());
            grown.extend_from_slice(&crc.to_le_bytes());
            grown.extend_from_slice(&payload);
        }
        offset += 16 + len;
    }
    assert!(grown.len() as u64 > SEGMENT_LIMIT);
    let mut encoder = lz4_flex::frame::FrameEncoder::new(Vec::new());
    encoder.write_all(&grown).unwrap();
    let mut out = bytes[..28].to_vec();
    out.extend_from_slice(&encoder.finish().unwrap());
    let sha = <sha2::Sha256 as sha2::Digest>::digest(&grown);
    out.extend_from_slice(&sha);
    out.extend_from_slice(&[0; 12]);
    std::fs::write(&base, out).unwrap();
    declare_body_len(&base, grown.len() as u64);

    let db = open(dir.path()).expect("open");
    assert_eq!(db.nodes.len(), 1);
}

#[test]
fn segment_above_the_reader_limit_is_reported_by_name_and_size() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = open_with(dir.path(), Some("frontier_only")).unwrap();
    db.add_node(node(1, None, None)).unwrap();
    db.save_state().unwrap();
    drop(db);
    let base = segments(dir.path(), 'B').pop().unwrap();
    declare_body_len(&base, 3 * 1024 * 1024 * 1024);

    let error = open(dir.path()).err().expect("open must refuse");
    assert!(error.starts_with("JOURNAL_SEGMENT_TOO_LARGE"), "{error}");
    assert!(error.contains("declares 3221225472"), "{error}");
    assert!(base.exists());
}
