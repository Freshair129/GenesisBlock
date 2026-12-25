// Every stored vector must be reachable through the HNSW graph
// (RCA--ISSUE-294-HNSW-REVERSE-LINK).
//
// `hnsw_rs` 0.3.4 stored some reverse links under the wrong layer, leaving about
// 1.5% of points with no incoming link at layer 0. The collections here are
// larger than EXACT_SCAN_MAX_SLOTS (4096) so no exhaustive scan can hide that.

use genesis_block_native::{HybridSearchInput, NodeInput, OpenOptions, Storage};
use std::fs;
use std::path::Path;

const DIM: u32 = 64;
const CLUSTERS: usize = 40;

fn fresh(name: &str) -> String {
    let p = format!("{}/{}", env!("CARGO_TARGET_TMPDIR"), name);
    if Path::new(&p).exists() {
        fs::remove_dir_all(&p).unwrap();
    }
    p
}

fn open_dim(path: &str, dim: u32) -> Storage {
    open_retaining(path, dim, None)
}

fn open_retaining(path: &str, dim: u32, retention: Option<&str>) -> Storage {
    Storage::open(OpenOptions {
        path: path.to_string(),
        page_cache_mb: Some(32),
        read_only: Some(false),
        vector_dim: Some(dim),
        retention: retention.map(str::to_string),
    })
    .unwrap()
}

fn node_input(id: &str, emb: Vec<f64>) -> NodeInput {
    NodeInput {
        id: Some(id.to_string()),
        labels: vec![],
        props: None,
        embedding: Some(emb),
        lang: None,
        valid_from: None,
        caused_by: None,
        ttl: None,
        collection: None,
    }
}

fn next_unit(seed: &mut u64) -> f64 {
    *seed = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    let unit = (*seed >> 11) as f64 / ((1u64 << 53) as f64);
    unit * 2.0 - 1.0
}

/// Unit vectors scattered around `CLUSTERS` seeded centres.
fn clustered_vectors(count: usize) -> Vec<Vec<f64>> {
    let mut seed = 0x294;
    let centres: Vec<Vec<f64>> = (0..CLUSTERS)
        .map(|_| (0..DIM).map(|_| next_unit(&mut seed)).collect())
        .collect();
    (0..count)
        .map(|index| {
            let mut vector: Vec<f64> = centres[index % CLUSTERS]
                .iter()
                .map(|value| value + 0.1 * next_unit(&mut seed))
                .collect();
            let norm = vector.iter().map(|value| value * value).sum::<f64>().sqrt();
            vector.iter_mut().for_each(|value| *value /= norm);
            vector
        })
        .collect()
}

fn build_sequential(name: &str, count: usize) -> (Storage, Vec<Vec<f64>>) {
    let s = open_dim(&fresh(name), DIM);
    let vectors = clustered_vectors(count);
    for (index, vector) in vectors.iter().enumerate() {
        s.add_node(node_input(&format!("v{index}"), vector.clone()))
            .unwrap();
    }
    (s, vectors)
}

fn build_bulk_into(s: Storage, count: usize) -> (Storage, Vec<Vec<f64>>) {
    let vectors = clustered_vectors(count);
    s.bulk_add_nodes(
        vectors
            .iter()
            .enumerate()
            .map(|(index, vector)| node_input(&format!("v{index}"), vector.clone()))
            .collect(),
    )
    .unwrap();
    (s, vectors)
}

fn build_bulk(name: &str, count: usize) -> (Storage, Vec<Vec<f64>>) {
    build_bulk_into(open_dim(&fresh(name), DIM), count)
}

/// Stored vectors that are not their own nearest neighbour.
fn self_misses(s: &Storage, vectors: &[Vec<f64>]) -> usize {
    vectors
        .iter()
        .enumerate()
        .filter(|(index, vector)| {
            let hits = s
                .hybrid_search(HybridSearchInput {
                    query_vector: vector.to_vec(),
                    k: 1,
                    alpha: None,
                    lang: None,
                    as_of: None,
                    collection: None,
                    ef_search: None,
                    oversample: None,
                })
                .unwrap();
            hits.first()
                .is_none_or(|hit| hit.node.id != format!("v{index}"))
        })
        .count()
}

fn assert_reachable(s: &Storage, vectors: &[Vec<f64>], context: &str) {
    let misses = self_misses(s, vectors);
    let total = vectors.len();
    println!("{context}: {misses} of {total} vectors missed");
    assert!(
        misses <= total / 1000,
        "{context}: {misses} of {total} vectors unreachable (more than 0.1%)"
    );
}

#[test]
fn self_recall_sequential_insert() {
    // 5,000 > EXACT_SCAN_MAX_SLOTS, so the HNSW path is taken.
    let (s, vectors) = build_sequential("self_recall_seq", 5_000);
    s.flush_index();
    assert_reachable(&s, &vectors, "sequential insert");
}

#[test]
fn self_recall_bulk_insert() {
    let (s, vectors) = build_bulk("self_recall_bulk", 10_000);
    s.flush_index();
    assert_reachable(&s, &vectors, "bulk insert");
}

#[test]
fn self_recall_survives_reopen() {
    let path = fresh("self_recall_reopen");
    // "full" retention: a checkpoint writes the snapshot without folding the
    // journal. The default profile folds first, which fails at this size with
    // COMPACTION_PROOF_TOO_LARGE and leaves no snapshot to reopen from.
    let vectors = {
        let s = open_retaining(&path, DIM, Some("full"));
        let (s, vectors) = build_bulk_into(s, 10_000);
        s.flush_index();
        s.save_state().unwrap();
        vectors
    };
    // The reopen must load the vectors from the snapshot, not only replay the
    // WAL. Opening a new store already writes an empty snapshot, so check that
    // the arena file holds all 10,000 f32 vectors, not merely that it exists.
    assert!(Path::new(&path).join("state.json").exists());
    let arena = fs::metadata(Path::new(&path).join("vec_default.bin"))
        .unwrap()
        .len();
    assert!(
        arena >= 10_000 * u64::from(DIM) * 4,
        "snapshot arena holds only {arena} bytes"
    );
    let s = open_retaining(&path, DIM, Some("full"));
    s.flush_index();
    assert_reachable(&s, &vectors, "reopen");
}
