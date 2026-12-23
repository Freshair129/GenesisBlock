//! Damaged tail of `wal/active.gwal` (RCA--JOURNAL-TAIL-CRC-2026-12-23).

use genesis_block_native::{NodeInput, OpenOptions, Storage};
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

const ACTIVE_HEADER: usize = 14;
const FRAME_HEADER: usize = 16;

fn open_as(dir: &TempDir, read_only: bool) -> Result<Storage, String> {
    Storage::open(OpenOptions {
        path: dir.path().to_string_lossy().into_owned(),
        page_cache_mb: Some(16),
        read_only: Some(read_only),
        vector_dim: Some(4),
        retention: Some("full".into()),
    })
    .map_err(|e| e.reason.clone())
}

fn add(s: &Storage, id: &str) {
    s.add_node(NodeInput {
        id: Some(id.into()),
        labels: vec![],
        props: None,
        embedding: None,
        lang: None,
        valid_from: None,
        caused_by: None,
        ttl: None,
        collection: None,
    })
    .unwrap();
}

/// Three acknowledged nodes in the active file.
fn database() -> (TempDir, PathBuf, Vec<u8>) {
    let dir = TempDir::new().unwrap();
    let s = open_as(&dir, false).unwrap();
    for id in ["a", "b", "c"] {
        add(&s, id);
    }
    drop(s);
    let active = dir.path().join("wal").join("active.gwal");
    let bytes = fs::read(&active).unwrap();
    (dir, active, bytes)
}

fn frame_offsets(bytes: &[u8]) -> Vec<usize> {
    let mut offsets = Vec::new();
    let mut at = ACTIVE_HEADER;
    while at + FRAME_HEADER <= bytes.len() {
        offsets.push(at);
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        at += FRAME_HEADER + len;
    }
    assert_eq!(at, bytes.len(), "the undamaged file is whole frames");
    offsets
}

fn torn_copy(dir: &TempDir, offset: usize) -> Option<Vec<u8>> {
    fs::read(
        dir.path()
            .join("wal")
            .join(format!("active.gwal.torn-{offset}")),
    )
    .ok()
}

/// The open succeeds, the removed bytes are kept, and the database accepts
/// writes that survive another open.
fn assert_truncated_and_usable(dir: &TempDir, offset: usize, removed: &[u8]) {
    let s = open_as(dir, false).unwrap();
    assert_eq!(torn_copy(dir, offset).as_deref(), Some(removed));
    add(&s, "after");
    drop(s);
    let s = open_as(dir, false).unwrap();
    assert!(s.get_u32("after").is_some());
    assert!(s.get_u32("a").is_some());
}

fn assert_refused_and_unchanged(dir: &TempDir, active: &PathBuf, damaged: &[u8], offset: usize) {
    let error = open_as(dir, false).err().expect("open must refuse");
    assert!(error.contains("JOURNAL_PREFLIGHT_FAILED"), "{error}");
    assert!(error.contains(&format!("offset {offset}")), "{error}");
    assert_eq!(fs::read(active).unwrap(), damaged);
}

#[test]
fn zero_filled_tail_is_truncated_and_kept() {
    let (dir, active, mut bytes) = database();
    let end = bytes.len();
    bytes.extend_from_slice(&[0; 4096]);
    fs::write(&active, &bytes).unwrap();
    assert_truncated_and_usable(&dir, end, &[0; 4096]);
}

#[test]
fn unfinished_last_frame_is_truncated_and_kept() {
    let (dir, active, mut bytes) = database();
    let end = bytes.len();
    let mut torn = Vec::new();
    torn.extend_from_slice(&400u32.to_le_bytes());
    torn.extend_from_slice(&999u64.to_le_bytes());
    torn.extend_from_slice(&[0xAB; 11]);
    bytes.extend_from_slice(&torn);
    fs::write(&active, &bytes).unwrap();
    assert_truncated_and_usable(&dir, end, &torn);
}

#[test]
fn bad_crc_in_the_last_frame_is_refused() {
    let (dir, active, mut bytes) = database();
    let last = *frame_offsets(&bytes).last().unwrap();
    let flip = bytes.len() - 2;
    bytes[flip] ^= 0xFF;
    fs::write(&active, &bytes).unwrap();
    assert_refused_and_unchanged(&dir, &active, &bytes, last);
}

#[test]
fn bad_crc_before_a_valid_frame_is_refused() {
    let (dir, active, mut bytes) = database();
    let first = frame_offsets(&bytes)[0];
    bytes[first + FRAME_HEADER + 1] ^= 0xFF;
    fs::write(&active, &bytes).unwrap();
    assert_refused_and_unchanged(&dir, &active, &bytes, first);
}

#[test]
fn damaged_length_before_a_valid_frame_is_refused() {
    let (dir, active, mut bytes) = database();
    let first = frame_offsets(&bytes)[0];
    bytes[first + 2] ^= 0x10; // +1 MiB: past the end of the file
    fs::write(&active, &bytes).unwrap();
    assert_refused_and_unchanged(&dir, &active, &bytes, first);
}

#[test]
fn read_only_open_of_a_torn_tail_writes_nothing() {
    let (dir, active, mut bytes) = database();
    let end = bytes.len();
    bytes.extend_from_slice(&[0; 4096]);
    fs::write(&active, &bytes).unwrap();
    let s = open_as(&dir, true).unwrap();
    assert!(s.get_u32("c").is_some());
    drop(s);
    assert_eq!(fs::read(&active).unwrap(), bytes);
    assert_eq!(torn_copy(&dir, end), None);
}
