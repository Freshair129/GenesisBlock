//! Databases written by the released v0.2.9 and v0.2.10 servers must open on
//! this engine and return the same data.
//!
//! The fixtures under `tests/fixtures/upgrade/` were written by the official
//! Linux server binaries with `scripts/make_upgrade_fixtures.py`. The data is
//! synthetic. `identity.bin` is the throwaway key of that run; without it the
//! fixture would not be the database an upgrading user has.

use genesis_block_native::{OpenOptions, Storage};
use serde_json::{json, Value};
use std::{fs, path::Path};
use tempfile::TempDir;

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Same defaults as an upgrading user who sets nothing.
fn open(path: &Path) -> Storage {
    Storage::open(OpenOptions {
        path: path.to_string_lossy().into_owned(),
        page_cache_mb: None,
        read_only: None,
        vector_dim: None,
        retention: None,
    })
    .unwrap()
}

/// The query vector of node `i`, as the generator computes it.
fn vector(i: u32) -> Vec<f64> {
    (0..8u32)
        .map(|j| {
            f64::from((i * 7 + j * 3) % 11) / 7.0
                + f64::from(j) / 13.0
                + f64::from(i * (j + 1)) / 997.0
        })
        .collect()
}

fn doc_count(storage: &Storage) -> usize {
    let rows = storage.execute_hql("MATCH (n:Doc) LIMIT 1000").unwrap();
    rows.as_array().expect("MATCH returns rows").len()
}

fn targets_of(storage: &Storage, id: &str) -> Vec<String> {
    let args = serde_json::from_value(json!({"direction": "out"})).unwrap();
    storage
        .neighbors(id.into(), args, false)
        .unwrap()
        .into_iter()
        .map(|hit| hit.node.id)
        .collect()
}

fn assert_old_data(storage: &Storage, expected: &Value) {
    storage.flush_index();
    assert_eq!(expected["nodes"], 40);
    assert_eq!(doc_count(storage), 40);

    let args = serde_json::from_value(json!({
        "query_vector": vector(12), "k": 3, "collection": "upg"
    }))
    .unwrap();
    let nearest: Vec<Value> = storage
        .hybrid_search(args)
        .unwrap()
        .into_iter()
        .map(|hit| Value::String(hit.node.id))
        .collect();
    assert_eq!(Value::Array(nearest), expected["nearest"]);

    // e3 was retracted; e4 was not.
    assert!(targets_of(storage, "n3").is_empty());
    assert_eq!(targets_of(storage, "n4"), ["n5"]);

    // n5 was superseded.
    let revised = storage
        .execute_hql("MATCH (n:Doc) LIMIT 1000")
        .unwrap()
        .to_string();
    assert!(revised.contains("\"revised\":true"), "n5 lost its revision");

    let query = serde_json::from_value(json!({
        "namespace": "upgrade", "table": "item", "columns": ["item.id", "item.qty"],
        "joins": [], "filters": []
    }))
    .unwrap();
    let mut rows: Vec<(String, i64)> = storage
        .query_relational(query)
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["item.id"].as_str().unwrap().to_string(),
                row["item.qty"].as_i64().unwrap(),
            )
        })
        .collect();
    rows.sort();
    // b was updated and c was deleted.
    assert_eq!(rows, [("a".to_string(), 1), ("b".to_string(), 20)]);
}

fn upgrade_from(version: &str) {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/upgrade");
    let expected: Value = serde_json::from_str(
        &fs::read_to_string(fixtures.join(format!("{version}.expected.json"))).unwrap(),
    )
    .unwrap();
    let dir = TempDir::new().unwrap();
    copy_tree(&fixtures.join(version), dir.path());

    let storage = open(dir.path());
    assert_old_data(&storage, &expected);
    storage.save_state().unwrap();
    drop(storage);

    // The upgraded database takes a write and keeps everything after reopen.
    let storage = open(dir.path());
    assert_old_data(&storage, &expected);
    let node = serde_json::from_value(json!({"id": "after-upgrade", "labels": ["New"]})).unwrap();
    storage.add_node(node).unwrap();
    storage.save_state().unwrap();
    drop(storage);

    let storage = open(dir.path());
    assert_old_data(&storage, &expected);
    let added = storage.execute_hql("MATCH (n:New) LIMIT 10").unwrap();
    assert_eq!(added.as_array().unwrap().len(), 1);
}

#[test]
fn opens_a_database_written_by_v0_2_9() {
    upgrade_from("v0.2.9");
}

#[test]
fn opens_a_database_written_by_v0_2_10() {
    upgrade_from("v0.2.10");
}
