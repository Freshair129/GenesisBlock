//! Regression for the active-row identity lookup scanning every row revision in
//! the namespace (FUNG #135). Upserting an existing row must not get slower as
//! revisions of rows in *other* tables accumulate in the same namespace.

use genesis_block_native::{
    OpenOptions, RelationalColumn, RelationalColumnType, RelationalMutationBatch,
    RelationalMutationKind, RelationalRowMutation, RelationalSchemaPackage, RelationalTable,
    Storage,
};
use serde_json::json;
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn schema() -> RelationalSchemaPackage {
    RelationalSchemaPackage {
        namespace: "scaling_test".into(),
        schema_version: 1,
        previous_version: None,
        package_id: "550e8400-e29b-41d4-a716-446655440135".into(),
        schema_hash: String::new(),
        tables: ["records", "chunks"]
            .into_iter()
            .map(|name| RelationalTable {
                name: name.into(),
                columns: vec![
                    RelationalColumn::required("id", RelationalColumnType::Text),
                    RelationalColumn::required("value", RelationalColumnType::Text),
                ],
                primary_key: vec!["id".into()],
                foreign_keys: vec![],
                indexes: vec![],
            })
            .collect(),
        named_queries: vec![],
    }
}

fn apply(
    storage: &Storage,
    table: &str,
    kind: RelationalMutationKind,
    id: String,
    value: String,
) -> Duration {
    let batch = RelationalMutationBatch {
        mutation_id: uuid::Uuid::new_v4().to_string(),
        namespace: "scaling_test".into(),
        schema_version: 1,
        operations: vec![RelationalRowMutation {
            table: table.into(),
            kind,
            values: json!({"id": id, "value": value}),
            key: None,
        }],
    };
    let started = Instant::now();
    storage.apply_relational_batch(batch).unwrap();
    started.elapsed()
}

fn upsert_long_lived(storage: &Storage, value: String) -> Duration {
    apply(
        storage,
        "records",
        RelationalMutationKind::Upsert,
        "long-lived".into(),
        value,
    )
}

/// A store with one long-lived row and `other_rows` rows in another table.
fn store(other_rows: usize) -> (TempDir, Storage) {
    let dir = TempDir::new().unwrap();
    let storage = Storage::open(OpenOptions {
        path: dir.path().to_string_lossy().into_owned(),
        page_cache_mb: Some(16),
        read_only: Some(false),
        vector_dim: Some(2),
        retention: Some("full".into()),
    })
    .unwrap();
    storage.register_relational_schema(schema()).unwrap();
    apply(
        &storage,
        "records",
        RelationalMutationKind::Insert,
        "long-lived".into(),
        "v0".into(),
    );
    for n in 0..other_rows {
        apply(
            &storage,
            "chunks",
            RelationalMutationKind::Insert,
            format!("row-{n}"),
            "x".into(),
        );
    }
    (dir, storage)
}

fn median(mut samples: Vec<Duration>) -> Duration {
    samples.sort();
    samples[samples.len() / 2]
}

#[test]
fn upsert_of_existing_row_does_not_scale_with_other_table_revisions() {
    const WARM_UP: usize = 10;
    const SAMPLE: usize = 41;
    const OTHER_ROWS: usize = 4000;
    let (_small_dir, small) = store(0);
    let (_large_dir, large) = store(OTHER_ROWS);

    // Every upsert waits for the disk. Alternate between the stores so a slow
    // disk affects both, and compare medians so single stalls do not count.
    let (mut small_samples, mut large_samples) = (Vec::new(), Vec::new());
    for i in 0..WARM_UP + SAMPLE {
        let small_time = upsert_long_lived(&small, format!("r{i}"));
        let large_time = upsert_long_lived(&large, format!("r{i}"));
        if i >= WARM_UP {
            small_samples.push(small_time);
            large_samples.push(large_time);
        }
    }
    let (small, large) = (median(small_samples), median(large_samples));

    let ratio = large.as_secs_f64() / small.as_secs_f64();
    eprintln!("small {small:?} large {large:?} ratio {ratio:.2}");
    assert!(
        ratio < 2.0,
        "upsert latency grew {ratio:.2}x with {OTHER_ROWS} other row revisions \
         (small {small:?}, large {large:?})"
    );
}
