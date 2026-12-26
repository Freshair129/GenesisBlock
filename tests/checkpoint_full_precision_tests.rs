// Event signatures cover the serialized event, so a stored float must parse back
// to the exact value that was signed (RCA--CHECKPOINT-FLOAT-ROUNDTRIP). The other
// checkpoint tests use short literals such as 0.25, which always do.

use genesis_block_native::{
    BackupExportRequest, BackupRestoreRequest, NodeInput, OpenOptions, Storage,
};
use std::path::Path;

const DIM: u32 = 64;

fn open(path: &Path, retention: Option<&str>) -> Storage {
    Storage::open(OpenOptions {
        path: path.to_string_lossy().into_owned(),
        page_cache_mb: Some(16),
        read_only: Some(false),
        vector_dim: Some(DIM),
        retention: retention.map(str::to_string),
    })
    .unwrap()
}

fn unit_vector(seed: &mut u64) -> Vec<f64> {
    let mut vector: Vec<f64> = (0..DIM)
        .map(|_| {
            *seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (*seed >> 11) as f64 / ((1u64 << 53) as f64) * 2.0 - 1.0
        })
        .collect();
    let norm = vector.iter().map(|value| value * value).sum::<f64>().sqrt();
    vector.iter_mut().for_each(|value| *value /= norm);
    vector
}

fn checkpoint_backup_and_restore(retention: Option<&str>) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("db");
    let storage = open(&root, retention);
    let mut seed = 7;
    for index in 0..32 {
        storage
            .add_node(NodeInput {
                id: Some(format!("n{index}")),
                labels: vec![],
                props: None,
                embedding: Some(unit_vector(&mut seed)),
                lang: None,
                valid_from: None,
                caused_by: None,
                ttl: None,
                collection: None,
            })
            .unwrap();
    }

    storage.save_state().expect("checkpoint");
    let bundle_path = dir.path().join("backup.genesis");
    let info = storage
        .export_backup(BackupExportRequest {
            destination: bundle_path.clone(),
        })
        .expect("export");
    let target_root = dir.path().join("restored");
    Storage::restore_backup(BackupRestoreRequest {
        bundle_path,
        target_root: target_root.clone(),
        expected_sha256: info.sha256,
    })
    .expect("restore");

    let restored = open(&target_root, retention);
    for index in 0..32 {
        assert!(restored.node_view(&format!("n{index}")).is_some());
    }
}

#[test]
fn full_precision_embeddings_checkpoint_and_restore_by_default() {
    checkpoint_backup_and_restore(None);
}

#[test]
fn full_precision_embeddings_checkpoint_and_restore_with_full_retention() {
    checkpoint_backup_and_restore(Some("full"));
}
