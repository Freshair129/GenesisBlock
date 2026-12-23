// Every stored vector must be reachable by a search for itself
// (.brain/rca/2026-12-22-hnsw-unreachable-upper-level-points.md, issue #294).
//
// hnsw_rs 0.3.4 filed reverse links under the new point's top layer, leaving
// some upper-layer points with no incoming link at layer 0. The collection is
// deliberately larger than EXACT_SCAN_MAX_SLOTS (4096) so searches take the
// HNSW path, where no exact scan can hide an unreachable point.

use genesis_block_native::{HybridSearchInput, NodeInput, OpenOptions, Storage};
use std::fs;

const DIM: usize = 64;
const NODES: usize = 6000;
const CLUSTERS: usize = 40;

/// HNSW is approximate, so a few misses are legitimate. The defect missed about
/// 1.5% of points; a healthy graph misses far less than this 0.2% allowance.
const MAX_MISSED: usize = NODES / 500;

fn next_unit(seed: &mut u64) -> f64 {
    *seed = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (*seed >> 11) as f64 / ((1u64 << 53) as f64) * 2.0 - 1.0
}

#[test]
fn every_vector_is_reachable_by_its_own_search() {
    let path = format!("{}/hnsw_reachability", env!("CARGO_TARGET_TMPDIR"));
    let _ = fs::remove_dir_all(&path);
    let storage = Storage::open(OpenOptions {
        path: path.clone(),
        page_cache_mb: Some(64),
        read_only: Some(false),
        vector_dim: Some(DIM as u32),
        retention: None,
    })
    .unwrap();

    let mut seed = 0x0294_2026_1222_u64;
    let centres: Vec<Vec<f64>> = (0..CLUSTERS)
        .map(|_| (0..DIM).map(|_| next_unit(&mut seed)).collect())
        .collect();
    let vectors: Vec<Vec<f64>> = (0..NODES)
        .map(|i| {
            centres[i % CLUSTERS]
                .iter()
                .map(|c| c + 0.9 * next_unit(&mut seed))
                .collect()
        })
        .collect();

    storage
        .bulk_add_nodes(
            vectors
                .iter()
                .enumerate()
                .map(|(i, v)| NodeInput {
                    id: Some(format!("v{i}")),
                    labels: vec![],
                    props: None,
                    embedding: Some(v.clone()),
                    lang: None,
                    valid_from: None,
                    caused_by: None,
                    ttl: None,
                    collection: None,
                })
                .collect(),
        )
        .unwrap();
    storage.flush_index();

    let missed = vectors
        .iter()
        .enumerate()
        .filter(|(i, v)| {
            let hits = storage
                .hybrid_search(HybridSearchInput {
                    query_vector: (*v).clone(),
                    k: 1,
                    alpha: None,
                    lang: None,
                    as_of: None,
                    collection: None,
                    ef_search: Some(400),
                    oversample: None,
                })
                .unwrap();
            hits.first().map(|h| h.node.id != format!("v{i}")) != Some(false)
        })
        .count();

    drop(storage);
    let _ = fs::remove_dir_all(&path);
    assert!(
        missed <= MAX_MISSED,
        "{missed} of {NODES} stored vectors were not returned for their own query (allowed {MAX_MISSED})"
    );
}
