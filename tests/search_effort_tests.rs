//! `ef_search` comes from callers and from stored collection defaults. A huge
//! value must not make `hnsw_rs` allocate by it: a failed allocation aborts the
//! process.

use genesis_block_native::{HybridSearchInput, NodeInput, OpenOptions, Storage};
use serde_json::json;
use tempfile::TempDir;

fn storage_with_collection(ef_search: Option<u32>) -> (Storage, TempDir) {
    let dir = TempDir::new().unwrap();
    let storage = Storage::open(OpenOptions {
        path: dir.path().to_string_lossy().into_owned(),
        page_cache_mb: Some(16),
        read_only: Some(false),
        vector_dim: Some(4),
        retention: None,
    })
    .unwrap();
    storage
        .create_collection(
            "c".into(),
            "synthetic".into(),
            4,
            None,
            None,
            ef_search,
            None,
        )
        .unwrap();
    let node: NodeInput = serde_json::from_value(json!({
        "id": "n1", "labels": ["Doc"], "collection": "c", "embedding": [1.0, 0.0, 0.0, 0.5]
    }))
    .unwrap();
    storage.add_node(node).unwrap();
    storage.flush_index();
    (storage, dir)
}

fn search(storage: &Storage, ef_search: Option<u32>) -> Vec<String> {
    let input: HybridSearchInput = serde_json::from_value(json!({
        "query_vector": [1.0, 0.0, 0.0, 0.5], "k": 1, "collection": "c",
        "ef_search": ef_search
    }))
    .unwrap();
    storage
        .hybrid_search(input)
        .unwrap()
        .into_iter()
        .map(|hit| hit.node.id)
        .collect()
}

#[test]
fn huge_per_query_ef_search_is_clamped() {
    let (storage, _dir) = storage_with_collection(None);
    assert_eq!(search(&storage, Some(u32::MAX)), ["n1"]);
}

#[test]
fn huge_stored_collection_ef_search_is_clamped() {
    let (storage, _dir) = storage_with_collection(Some(u32::MAX));
    assert_eq!(search(&storage, None), ["n1"]);
}

#[test]
fn huge_engine_wide_ef_search_is_clamped() {
    let (storage, _dir) = storage_with_collection(None);
    storage.set_index_params(200, u32::MAX);
    assert_eq!(search(&storage, None), ["n1"]);
}
