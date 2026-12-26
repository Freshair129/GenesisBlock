use genesis_block_native::{NodeInput, OpenOptions, Storage};

fn fresh(name: &str) -> String {
    let p = format!("{}/{}", env!("CARGO_TARGET_TMPDIR"), name);
    let _ = std::fs::remove_dir_all(&p);
    p
}

fn open(path: &str) -> Storage {
    Storage::open(OpenOptions {
        path: path.to_string(),
        page_cache_mb: Some(32),
        read_only: Some(false),
        vector_dim: Some(4),
        retention: None,
    })
    .unwrap()
}

fn add(s: &Storage, id: &str) {
    s.add_node(NodeInput {
        id: Some(id.to_string()),
        labels: vec!["Doc".to_string()],
        props: None,
        embedding: Some(vec![1.0, 0.0, 0.0, 0.0]),
        lang: None,
        valid_from: None,
        caused_by: None,
        ttl: None,
        collection: None,
    })
    .unwrap();
}

fn live(s: &Storage, id: &str) -> bool {
    s.nodes.iter().any(|e| e.value().id == id)
}

#[test]
fn hourly_maintenance_keeps_a_node_without_edges() {
    let path = fresh("maintenance_keeps_edgeless");
    let s = open(&path);
    add(&s, "lonely");
    s.flush_index();

    s.perform_autonomic_optimization().unwrap();
    assert!(
        live(&s, "lonely"),
        "maintenance deleted a node that has no edges"
    );

    s.save_state().unwrap();
    drop(s);
    assert!(
        live(&open(&path), "lonely"),
        "the node is gone after reopen"
    );
}

#[test]
fn hourly_maintenance_still_removes_an_expired_node() {
    let s = open(&fresh("maintenance_removes_expired"));
    s.add_node(NodeInput {
        id: Some("short-lived".to_string()),
        labels: vec![],
        props: None,
        embedding: None,
        lang: None,
        valid_from: None,
        caused_by: None,
        ttl: Some(1),
        collection: None,
    })
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2100));

    s.perform_autonomic_optimization().unwrap();
    assert!(!live(&s, "short-lived"));
}

#[test]
fn hourly_maintenance_records_no_meta_history() {
    let s = open(&fresh("maintenance_no_history"));
    add(&s, "lonely");
    s.flush_index();

    s.perform_autonomic_optimization().unwrap();
    assert!(s.get_meta_history(0).is_empty());
}

#[test]
fn meta_history_keeps_at_most_24_entries_per_cluster() {
    let s = open(&fresh("maintenance_history_cap"));
    add(&s, "member");
    s.flush_index();

    for _ in 0..30 {
        s.generate_meta_graph().unwrap();
    }
    assert_eq!(s.get_meta_history(0).len(), 24);
}
