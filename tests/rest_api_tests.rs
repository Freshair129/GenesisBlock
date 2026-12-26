//! REST API integration tests — exercises all 25 /v1/* routes via in-process
//! Axum oneshot calls (no TCP socket). Each test gets its own TempDir so
//! there is no shared state between tests.
//!
//! Run: `cargo test --test rest_api_tests`

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use genesis_block_native::router::{build_router, AppState};
use genesis_block_native::{
    AccessAction, AccessContext, AccessGrant, AccessPolicy, AccessPolicyMode, AccessResource,
    MetaEdge, OpenOptions, PolicyAdminActor, Storage, SuperNode,
};
use http_body_util::BodyExt;
use parking_lot::RwLock;
use serde_json::{json, Value};
use tempfile::TempDir;
use tower::ServiceExt;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

#[tokio::test]
async fn wave_b_collection_validation_and_edge_history_parity() {
    let dir = TempDir::new().unwrap();
    let storage = Storage::open(OpenOptions {
        path: dir.path().to_string_lossy().into_owned(),
        page_cache_mb: Some(16),
        read_only: Some(false),
        vector_dim: Some(2),
        retention: Some("full".into()),
    })
    .unwrap();
    let storage = Arc::new(RwLock::new(storage));
    let frontier_before = storage.read().stable_frontier();
    let app = build_router(AppState {
        storage: storage.clone(),
        api_key: None,
        query_admission: Arc::new(tokio::sync::Semaphore::new(8)),
    });
    let (status, _) = post_json(
        &app,
        "/v1/collection/create",
        json!({"name":"bad","model":"m","dim":65537}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(storage.read().stable_frontier(), frontier_before);
    let (status, _) = post_json(
        &app,
        "/v1/collection/create",
        json!({"name":"empty","model":"m","dim":2,"metric":"cosine","quant":"f16","ef_search":123}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, collections) = get_json(&app, "/v1/collections").await;
    assert!(collections
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "empty" && c["ef_search"] == 123));
    for id in ["A", "B", "C", "D"] {
        assert_eq!(
            post_json(&app, "/v1/node/add", json!({"id":id,"labels":[]}))
                .await
                .0,
            StatusCode::OK
        );
    }
    assert_eq!(
        post_json(
            &app,
            "/v1/edge/add",
            json!({"id":"e","from":"A","to":"B","rel":"R"})
        )
        .await
        .0,
        StatusCode::OK
    );
    let first = storage.read().stable_frontier();
    assert_eq!(
        post_json(
            &app,
            "/v1/edge/add",
            json!({"id":"e","from":"C","to":"D","rel":"R"})
        )
        .await
        .0,
        StatusCode::OK
    );
    let query = json!({"contract_version":"query-ir.v1","request_id":"wave-b","operation":{"kind":"traverse","seed_id":"A","depth":1,"relations":["R"],"direction":"out"},"temporal":{"tx_as_of":first}});
    let (status, body) = post_json(&app, "/v1/query/ir", query).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"][0]["node"]["id"], "B");
    assert_eq!(
        storage.read().query_ir_capabilities()["collection_definition"]["durable"],
        true
    );
}

#[tokio::test]
async fn wave_c_core_query_and_batch_contract_reaches_rest_surface() {
    let (app, _dir) = make_app();

    let (status, _) = post_json(
        &app,
        "/v1/search/hybrid",
        json!({"query_vector": [], "k": 0}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "REST must expose the core k validation rather than silently returning an empty page"
    );

    for id in ["wave-c-a", "wave-c-b"] {
        assert_eq!(
            post_json(&app, "/v1/node/add", json!({"id": id, "labels": []}))
                .await
                .0,
            StatusCode::OK
        );
    }
    let (status, body) = post_json(
        &app,
        "/v1/batch",
        json!({
            "nodes": [],
            "edges": [{
                "id": "wave-c-edge",
                "from": "wave-c-a",
                "to": "wave-c-b",
                "rel": "LINK",
                "valid_from": "2020-01-02T03:04:05+07:00"
            }]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["edges"][0]["valid_from"], "2020-01-02T03:04:05+07:00");
}

fn make_app() -> (Router, TempDir) {
    let (app, dir, _) = make_app_with_storage();
    (app, dir)
}

fn make_app_with_storage() -> (Router, TempDir, Arc<RwLock<Storage>>) {
    let dir = TempDir::new().unwrap();
    let storage = Storage::open(OpenOptions {
        path: dir.path().to_str().unwrap().to_string(),
        page_cache_mb: Some(16),
        read_only: Some(false),
        vector_dim: None,
        retention: None,
    })
    .expect("Storage::open in test");
    let storage = Arc::new(RwLock::new(storage));
    let state = AppState {
        storage: storage.clone(),
        api_key: None,
        query_admission: Arc::new(tokio::sync::Semaphore::new(8)),
    };
    (build_router(state), dir, storage)
}

fn enable_enforced_policy(storage: &Storage) {
    storage
        .replace_access_policy(
            PolicyAdminActor {
                access: AccessContext {
                    principal: "local-owner".into(),
                    namespace: "default".into(),
                },
            },
            0,
            AccessPolicy {
                revision: 1,
                mode: AccessPolicyMode::Enforced,
                grants: vec![AccessGrant {
                    principal: "local-owner".into(),
                    action: AccessAction::ManagePolicy,
                    resource: AccessResource::Namespace("default".into()),
                }],
            },
        )
        .unwrap();
}

fn make_app_with_key(key: &str) -> (Router, TempDir) {
    let dir = TempDir::new().unwrap();
    let storage = Storage::open(OpenOptions {
        path: dir.path().to_str().unwrap().to_string(),
        page_cache_mb: Some(16),
        read_only: Some(false),
        vector_dim: None,
        retention: None,
    })
    .expect("Storage::open in test");
    let state = AppState {
        storage: Arc::new(RwLock::new(storage)),
        api_key: Some(key.to_string()),
        query_admission: Arc::new(tokio::sync::Semaphore::new(8)),
    };
    (build_router(state), dir)
}

/// Send a pre-built Request and return (status, parsed JSON body).
async fn oneshot(
    app: &Router,
    req: axum::http::Request<axum::body::Body>,
) -> (StatusCode, serde_json::Value) {
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, value)
}

/// POST a JSON value, return (status, parsed body).
async fn post_json(app: &Router, uri: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_string(&body).unwrap()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

/// GET, return (status, parsed body).
async fn get_json(app: &Router, uri: &str) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

/// GET, return (status, content-type header, raw text body) — for non-JSON
/// responses like `/metrics` (Prometheus text format).
async fn get_text(app: &Router, uri: &str) -> (StatusCode, String, String) {
    let req = Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let content_type = resp
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (status, content_type, text)
}

/// POST a raw string body (not JSON-encoded as an object), return status + raw text.
async fn post_raw(app: &Router, uri: &str, content_type: &str, raw: &str) -> (StatusCode, String) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", content_type)
        .body(Body::from(raw.to_owned()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

// ---------------------------------------------------------------------------
// Status endpoints
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_status_returns_open() {
    let (app, _dir) = make_app();
    let (status, body) = get_json(&app, "/v1/status").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["open"], json!(true));
    assert_eq!(body["read_only"], json!(false));
}

#[tokio::test]
async fn test_relational_u2_canonical_routes() {
    let (app, _dir) = make_app();
    let package = json!({
        "namespace": "restapp",
        "schema_version": 1,
        "previous_version": null,
        "package_id": "00000000-0000-4000-8000-000000000301",
        "schema_hash": "",
        "tables": [{
            "name": "notes",
            "columns": [
                {"name": "id", "column_type": "EntityId", "nullable": false},
                {"name": "title", "column_type": "Text", "nullable": false}
            ],
            "primary_key": ["id"],
            "foreign_keys": [],
            "indexes": []
        }],
        "named_queries": [{
            "name": "note_by_id",
            "parameters": [{"name": "note_id", "column_type": "EntityId"}],
            "query": {
                "namespace": "restapp",
                "table": "notes",
                "columns": ["notes.title"],
                "joins": [],
                "filters": [{"column": "notes.id", "value": {"$param": "note_id"}}],
                "limit": null
            },
            "default_limit": 1,
            "max_limit": 10
        }]
    });
    let (status, version) = post_json(&app, "/v1/relational/schema/register", package).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(version, json!(1));

    let (status, registered) = get_json(&app, "/v1/relational/schema/restapp").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(registered["schema_hash"].as_str().unwrap().len(), 64);

    let (status, receipt) = post_json(
        &app,
        "/v1/relational/mutate",
        json!({
            "mutation_id": "00000000-0000-4000-8000-000000000302",
            "namespace": "restapp",
            "schema_version": 1,
            "operations": [{
                "table": "notes",
                "kind": "Upsert",
                "values": {"id": "note-1", "title": "Canonical"},
                "key": null
            }]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt["affected_rows"], json!(1));

    let (status, rows) = post_json(
        &app,
        "/v1/relational/query",
        json!({
            "namespace": "restapp",
            "schema_version": 1,
            "query_name": "note_by_id",
            "parameters": {"note_id": "note-1"},
            "limit": 1
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rows, json!([{"notes.title": "Canonical"}]));

    let (status, _) = post_json(
        &app,
        "/v1/relational/query",
        json!({"namespace": "restapp", "table": "notes", "columns": ["notes.title"]}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// P2c: `/v1/status` exposes per-collection quant ops. For a quantized+rerank
/// collection the sidecar is on-disk (post-P0), so `sidecar_resident_bytes` must
/// be ≈0 (asserted == 0) — the field exists to PROVE the RAM win. `quant` and
/// `index_lag` must be present and correctly typed on the collection entry, and
/// `index_lag` also at the top level.
#[tokio::test]
async fn test_status_exposes_quant_ops() {
    let (app, _dir) = make_app();

    // A quantized (sq8) collection with an exact-f32 rerank sidecar.
    let (create_status, _) = post_json(
        &app,
        "/v1/collection/create",
        json!({
            "name": "quantized_rerank",
            "model": "bge-m3",
            "dim": 8,
            "quant": "sq8",
            "rerank": true,
        }),
    )
    .await;
    assert_eq!(create_status, StatusCode::OK);

    // Stage a node+vector so the sidecar has an on-disk row to size.
    let (add_status, _) = post_json(
        &app,
        "/v1/node/add",
        json!({
            "id": "n1",
            "labels": [],
            "embedding": [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8],
            "collection": "quantized_rerank",
        }),
    )
    .await;
    assert_eq!(add_status, StatusCode::OK);

    let (status, body) = get_json(&app, "/v1/status").await;
    assert_eq!(status, StatusCode::OK);

    // Top-level engine-global index_lag is present + numeric.
    assert!(
        body["index_lag"].is_u64(),
        "top-level index_lag must be a number: {}",
        body["index_lag"]
    );

    let collections = body["collections"]
        .as_array()
        .expect("status must carry a collections array");
    let entry = collections
        .iter()
        .find(|c| c["name"] == json!("quantized_rerank"))
        .expect("quantized_rerank collection must appear in status.collections");

    // quant string matches the created quant mode.
    assert_eq!(entry["quant"], json!("sq8"), "quant must be reported");
    // rerank sidecar is ON DISK post-P0 ⇒ resident bytes are 0 (proves the win).
    assert_eq!(
        entry["sidecar_resident_bytes"],
        json!(0),
        "on-disk sidecar must report 0 resident bytes (post-P0 RAM win)"
    );
    // The bytes moved to disk, not vanished: 1 row * dim 8 * 4B = 32 bytes.
    assert_eq!(
        entry["sidecar_disk_bytes"],
        json!(32),
        "sidecar_disk_bytes must reflect on-disk row bytes"
    );
    // arena resident bytes present + numeric.
    assert!(
        entry["arena_resident_bytes"].is_u64(),
        "arena_resident_bytes must be a number"
    );
    // index_lag present + numeric per-collection too (mirrors the global value).
    assert!(
        entry["index_lag"].is_u64(),
        "per-collection index_lag must be a number: {}",
        entry["index_lag"]
    );
    assert!(
        entry["coverage"].is_object(),
        "per-collection structural coverage must be present"
    );
    assert!(
        entry["coverage"]["state"].is_string(),
        "coverage state must be explicit"
    );
    assert!(
        entry["coverage"]["validated"].is_boolean(),
        "coverage validation flag must be explicit"
    );
}

#[tokio::test]
async fn test_swarm_status_has_peer_id() {
    let (app, _dir) = make_app();
    let (status, body) = get_json(&app, "/v1/swarm/status").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !body["peer_id"].as_str().unwrap_or("").is_empty(),
        "peer_id must be non-empty"
    );
}

#[tokio::test]
async fn test_swarm_status_has_merkle_root() {
    let (app, _dir) = make_app();
    let (status, body) = get_json(&app, "/v1/swarm/status").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["merkle_root"].is_string(),
        "merkle_root must be present (folded get_merkle_root); got: {body}"
    );
}

#[tokio::test]
async fn test_retrieve_context_tiered() {
    let (app, _dir) = make_app();
    let (st, _) = post_json(
        &app,
        "/v1/node/add",
        serde_json::json!({"id": "ctx_root", "labels": ["Doc"]}),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (status, body) = post_json(
        &app,
        "/v1/context/retrieve",
        serde_json::json!({"target_id": "ctx_root", "tier": "H1"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "retrieve_context failed: {body}");
    assert!(
        body["nodes"].is_array() && body["token_estimate"].is_number(),
        "ContextPackage shape expected; got: {body}"
    );
}

// ---------------------------------------------------------------------------
// Node
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_add_node_round_trip() {
    let (app, _dir) = make_app();
    let (status, body) = post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "node_a", "labels": ["Person"], "props": {"name": "Alice"} }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], json!("node_a"));
    assert!(body["labels"]
        .as_array()
        .unwrap()
        .contains(&json!("Person")));
}

#[tokio::test]
async fn test_supersede_node_updates_props() {
    let (app, _dir) = make_app();
    // Add original
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "n1", "labels": [], "props": {"v": 1} }),
    )
    .await;
    // Supersede
    let (status, body) = post_json(
        &app,
        "/v1/node/supersede",
        json!({ "id": "n1", "new_props": {"v": 2} }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["props"]["v"], json!(2));
    // The supersede creates a new version node; the `caused_by` chain is non-empty
    assert!(body["caused_by"] != Value::Null || body["id"].as_str().unwrap().starts_with("n1"));
}

// ---------------------------------------------------------------------------
// Edge
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_add_edge_visible_in_query() {
    let (app, _dir) = make_app();
    post_json(&app, "/v1/node/add", json!({ "id": "src", "labels": [] })).await;
    post_json(&app, "/v1/node/add", json!({ "id": "dst", "labels": [] })).await;
    let (e_status, edge) = post_json(
        &app,
        "/v1/edge/add",
        json!({ "id": "e1", "from": "src", "to": "dst", "rel": "LINKS" }),
    )
    .await;
    assert_eq!(e_status, StatusCode::OK);
    assert_eq!(edge["rel"], json!("LINKS"));

    // Query edges from src
    let (q_status, rows) =
        post_json(&app, "/v1/query", json!({ "from": "src", "rel": "LINKS" })).await;
    assert_eq!(q_status, StatusCode::OK);
    let arr = rows.as_array().unwrap();
    assert!(!arr.is_empty(), "query must return the added edge");
    assert_eq!(arr[0]["to"], json!("dst"));
}

#[tokio::test]
async fn test_retract_edge_hidden_from_current_view() {
    let (app, _dir) = make_app();
    post_json(&app, "/v1/node/add", json!({ "id": "ret_a", "labels": [] })).await;
    post_json(&app, "/v1/node/add", json!({ "id": "ret_b", "labels": [] })).await;
    post_json(
        &app,
        "/v1/edge/add",
        json!({ "id": "er1", "from": "ret_a", "to": "ret_b", "rel": "KNOWS" }),
    )
    .await;

    // Confirm the edge is visible via TRAVERSE before retraction
    let before_hql = serde_json::to_string("TRAVERSE FROM ret_a DEPTH 1 REL KNOWS").unwrap();
    let (pre_status, pre_body) =
        post_raw(&app, "/v1/query/hql", "application/json", &before_hql).await;
    assert_eq!(pre_status, StatusCode::OK);
    let pre: serde_json::Value = serde_json::from_str(&pre_body).unwrap();
    assert!(
        !pre.as_array().unwrap().is_empty(),
        "edge must be visible via TRAVERSE before retraction"
    );

    // Retract
    let (ret_status, _) = post_json(&app, "/v1/edge/retract", json!({ "id": "er1" })).await;
    assert_eq!(ret_status, StatusCode::OK);

    // TRAVERSE (uses neighbors()) now hides the retracted edge from current view
    let after_hql = serde_json::to_string("TRAVERSE FROM ret_a DEPTH 1 REL KNOWS").unwrap();
    let (post_status, post_body) =
        post_raw(&app, "/v1/query/hql", "application/json", &after_hql).await;
    assert_eq!(post_status, StatusCode::OK);
    let after: serde_json::Value = serde_json::from_str(&post_body).unwrap();
    assert!(
        after.as_array().unwrap().is_empty(),
        "retracted edge must be hidden from TRAVERSE current view"
    );

    // Raw /v1/query with include_invalid=true still finds the edge record (WAL-preserved)
    let (qi_status, rows_i) = post_json(
        &app,
        "/v1/query",
        json!({ "from": "ret_a", "include_invalid": true }),
    )
    .await;
    assert_eq!(qi_status, StatusCode::OK);
    assert!(
        !rows_i.as_array().unwrap().is_empty(),
        "retracted edge must remain accessible via include_invalid=true on /v1/query"
    );
}

#[tokio::test]
async fn test_retract_unknown_edge_returns_404() {
    let (app, _dir) = make_app();
    let (status, _) = post_json(&app, "/v1/edge/retract", json!({ "id": "no_such_edge" })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// Bitemporal current-view semantics for /v1/query
// ---------------------------------------------------------------------------
//
// `/v1/query` used to be a raw scan over every edge ever written, ignoring
// retraction and node supersession entirely. It now defaults to a
// current-view (bitemporally-valid-now) filter, with `as_of` (time travel)
// and `include_invalid: true` (escape hatch back to the old raw-scan
// behavior) as opt-ins — mirroring the visibility rule `TRAVERSE`/`neighbors`
// already use. See `Storage::query` / `Storage::is_currently_visible`.

#[tokio::test]
async fn v1_query_bitemporal_retracted_edge_as_of_and_current_view() {
    let (app, _dir) = make_app();
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "bt_a", "labels": [], "valid_from": "2020-01-01T00:00:00Z" }),
    )
    .await;
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "bt_b", "labels": [], "valid_from": "2020-01-01T00:00:00Z" }),
    )
    .await;
    post_json(
        &app,
        "/v1/edge/add",
        json!({
            "id": "bte1", "from": "bt_a", "to": "bt_b", "rel": "LINKS",
            "valid_from": "2020-01-01T00:00:00Z"
        }),
    )
    .await;

    // Before retraction: an as_of in the past still finds the edge.
    let (s1, r1) = post_json(
        &app,
        "/v1/query",
        json!({ "from": "bt_a", "as_of": "2021-01-01T00:00:00Z" }),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);
    assert!(
        !r1.as_array().unwrap().is_empty(),
        "edge must be visible via as_of before retraction"
    );

    // Retract it.
    let (ret_status, _) = post_json(&app, "/v1/edge/retract", json!({ "id": "bte1" })).await;
    assert_eq!(ret_status, StatusCode::OK);

    // Default current view (no as_of, no include_invalid): hidden.
    let (s2, r2) = post_json(&app, "/v1/query", json!({ "from": "bt_a" })).await;
    assert_eq!(s2, StatusCode::OK);
    assert!(
        r2.as_array().unwrap().is_empty(),
        "retracted edge must be hidden from the default current-view /v1/query"
    );

    // Time travel to before the retraction: still visible (retraction hasn't
    // happened yet as of that timestamp).
    let (s3, r3) = post_json(
        &app,
        "/v1/query",
        json!({ "from": "bt_a", "as_of": "2021-01-01T00:00:00Z" }),
    )
    .await;
    assert_eq!(s3, StatusCode::OK);
    assert!(
        !r3.as_array().unwrap().is_empty(),
        "as_of before the retraction must still find the edge, even after it was retracted"
    );

    // Escape hatch: include_invalid=true restores the old raw-scan behavior.
    let (s4, r4) = post_json(
        &app,
        "/v1/query",
        json!({ "from": "bt_a", "include_invalid": true }),
    )
    .await;
    assert_eq!(s4, StatusCode::OK);
    assert!(
        !r4.as_array().unwrap().is_empty(),
        "include_invalid=true must restore visibility of the retracted edge"
    );
}

#[tokio::test]
async fn v1_query_bitemporal_superseded_node_default_latest() {
    let (app, _dir) = make_app();
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "bt_hub", "labels": [], "valid_from": "2020-01-01T00:00:00Z" }),
    )
    .await;
    post_json(
        &app,
        "/v1/node/add",
        json!({
            "id": "bt_target", "labels": [], "props": {"version": 1},
            "valid_from": "2020-01-01T00:00:00Z"
        }),
    )
    .await;
    post_json(
        &app,
        "/v1/edge/add",
        json!({
            "id": "bte2", "from": "bt_hub", "to": "bt_target", "rel": "LINKS",
            "valid_from": "2020-01-01T00:00:00Z"
        }),
    )
    .await;

    // Pre-supersession: as_of in the past sees the edge.
    let (s0, r0) = post_json(
        &app,
        "/v1/query",
        json!({ "from": "bt_hub", "as_of": "2021-01-01T00:00:00Z" }),
    )
    .await;
    assert_eq!(s0, StatusCode::OK);
    assert!(
        !r0.as_array().unwrap().is_empty(),
        "edge must be visible before supersession via as_of"
    );

    // Supersede the target node: its live version now has valid_from ~ "now".
    let (sup_status, sup_body) = post_json(
        &app,
        "/v1/node/supersede",
        json!({ "id": "bt_target", "new_props": {"version": 2} }),
    )
    .await;
    assert_eq!(sup_status, StatusCode::OK);
    assert_eq!(sup_body["props"]["version"], json!(2));

    // Default (current) view: the engine keeps only the latest node version
    // in memory, so the edge naming that node is still reachable — this is
    // what "default view returns only the latest version" means in practice.
    let (s1, r1) = post_json(&app, "/v1/query", json!({ "from": "bt_hub" })).await;
    assert_eq!(s1, StatusCode::OK);
    assert!(
        !r1.as_array().unwrap().is_empty(),
        "edge must still be visible in the current view after supersession"
    );

    // Time travel to before the supersession now excludes the edge: the
    // live node's valid_from advanced to ~now (after 2021), so it — and any
    // edge naming it — falls out of view for a 2021 as_of.
    let (s2, r2) = post_json(
        &app,
        "/v1/query",
        json!({ "from": "bt_hub", "as_of": "2021-01-01T00:00:00Z" }),
    )
    .await;
    assert_eq!(s2, StatusCode::OK);
    assert!(
        r2.as_array().unwrap().is_empty(),
        "post-supersession, a pre-supersession as_of must no longer see the \
         (now-advanced) node, hiding the edge too"
    );
}

#[tokio::test]
async fn v1_query_bitemporal_no_flags_backward_compat() {
    let (app, _dir) = make_app();
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "bt_src", "labels": [] }),
    )
    .await;
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "bt_dst", "labels": [] }),
    )
    .await;
    let (e_status, _edge) = post_json(
        &app,
        "/v1/edge/add",
        json!({ "id": "bte3", "from": "bt_src", "to": "bt_dst", "rel": "LINKS" }),
    )
    .await;
    assert_eq!(e_status, StatusCode::OK);

    // No as_of, no include_invalid, nothing retracted or superseded: behaves
    // exactly like the old raw scan.
    let (q_status, rows) = post_json(
        &app,
        "/v1/query",
        json!({ "from": "bt_src", "rel": "LINKS" }),
    )
    .await;
    assert_eq!(q_status, StatusCode::OK);
    let arr = rows.as_array().unwrap();
    assert_eq!(
        arr.len(),
        1,
        "unflagged query on a fresh DB returns the edge exactly as before"
    );
    assert_eq!(arr[0]["to"], json!("bt_dst"));
}

// ---------------------------------------------------------------------------
// Bulk operations
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_bulk_add_nodes() {
    let (app, _dir) = make_app();
    let nodes = json!([
        { "id": "bulk1", "labels": ["Tag"] },
        { "id": "bulk2", "labels": ["Tag"] },
        { "id": "bulk3", "labels": ["Tag"] },
        { "id": "bulk4", "labels": ["Tag"] },
        { "id": "bulk5", "labels": ["Tag"] }
    ]);
    let (status, _) = post_json(&app, "/v1/bulk/nodes", nodes).await;
    assert_eq!(status, StatusCode::OK);

    // Verify all five are searchable via query
    let (qs, rows) = post_json(&app, "/v1/query", json!({ "from": "bulk3" })).await;
    // query by `from` with no rel returns adjacency — at least the endpoint responded OK
    assert_eq!(qs, StatusCode::OK);
    // confirm node exists: add an edge and traverse
    post_json(
        &app,
        "/v1/bulk/edges",
        json!([{ "id": "bke1", "from": "bulk1", "to": "bulk2", "rel": "R" }]),
    )
    .await;
    let (qs2, rows2) = post_json(&app, "/v1/query", json!({ "from": "bulk1", "rel": "R" })).await;
    assert_eq!(qs2, StatusCode::OK);
    assert_eq!(rows2.as_array().unwrap()[0]["to"], json!("bulk2"));
    // suppress unused warning
    let _ = rows;
}

// ---------------------------------------------------------------------------
// Batch (Storage::execute_batch — mixed nodes+edges, one all-or-nothing write)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_batch_round_trip_nodes_and_edges() {
    let (app, _dir) = make_app();
    let (status, body) = post_json(
        &app,
        "/v1/batch",
        json!({
            "nodes": [
                { "id": "batch_a", "labels": ["Tag"] },
                { "id": "batch_b", "labels": ["Tag"] }
            ],
            "edges": [
                { "id": "batch_e1", "from": "batch_a", "to": "batch_b", "rel": "LINKS" }
            ]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let nodes = body["nodes"].as_array().expect("batch response has nodes");
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[0]["id"], json!("batch_a"));
    assert_eq!(nodes[1]["id"], json!("batch_b"));

    let edges = body["edges"].as_array().expect("batch response has edges");
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0]["rel"], json!("LINKS"));

    // The edge must be immediately queryable — same transaction as the nodes.
    let (q_status, rows) = post_json(
        &app,
        "/v1/query",
        json!({ "from": "batch_a", "rel": "LINKS" }),
    )
    .await;
    assert_eq!(q_status, StatusCode::OK);
    assert_eq!(rows.as_array().unwrap()[0]["to"], json!("batch_b"));
}

#[tokio::test]
async fn test_batch_malformed_body_rejected() {
    let (app, _dir) = make_app();
    // `edges` is required (no #[serde(default)]) — omitting it must fail
    // deserialization rather than silently defaulting to an empty batch.
    let (status, _) = post_json(
        &app,
        "/v1/batch",
        json!({
            "nodes": [{ "id": "malformed_a", "labels": [] }]
        }),
    )
    .await;
    assert_ne!(
        status,
        StatusCode::OK,
        "a batch body missing the required `edges` field must not succeed"
    );
}

// ---------------------------------------------------------------------------
// Collections
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_create_and_list_collections() {
    let (app, _dir) = make_app();
    let (create_status, body) = post_json(
        &app,
        "/v1/collection/create",
        json!({ "name": "articles", "model": "text-embed-3", "dim": 128 }),
    )
    .await;
    assert_eq!(create_status, StatusCode::OK);
    assert_eq!(body["ok"], json!(true));

    let (list_status, list) = get_json(&app, "/v1/collections").await;
    assert_eq!(list_status, StatusCode::OK);
    let names: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["name"].as_str())
        .collect();
    assert!(
        names.contains(&"articles"),
        "newly created collection must appear in list: {:?}",
        names
    );
}

#[tokio::test]
async fn test_duplicate_collection_returns_400() {
    let (app, _dir) = make_app();
    post_json(
        &app,
        "/v1/collection/create",
        json!({ "name": "dup", "model": "m", "dim": 4 }),
    )
    .await;
    let (status, _) = post_json(
        &app,
        "/v1/collection/create",
        json!({ "name": "dup", "model": "m", "dim": 4 }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "duplicate collection must return 400"
    );
}

// ---------------------------------------------------------------------------
// Vector / search
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_hybrid_search_after_index_rebuild() {
    let (app, _dir) = make_app();

    // Create an explicit collection with dim=3
    post_json(
        &app,
        "/v1/collection/create",
        json!({ "name": "vtest", "model": "m", "dim": 3 }),
    )
    .await;

    // Add two nodes with embeddings into the collection
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "v1", "labels": [], "embedding": [1.0, 0.0, 0.0], "collection": "vtest" }),
    )
    .await;
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "v2", "labels": [], "embedding": [0.0, 1.0, 0.0], "collection": "vtest" }),
    )
    .await;

    // Force synchronous HNSW index build so the vectors are searchable
    let (rebuild_status, _) = post_json(&app, "/v1/bulk/rebuild", json!(null)).await;
    assert_eq!(rebuild_status, StatusCode::OK);

    // Search nearest to [0.9, 0.1, 0.0] — should be v1
    let (search_status, results) = post_json(
        &app,
        "/v1/search/hybrid",
        json!({ "query_vector": [0.9, 0.1, 0.0], "k": 1, "collection": "vtest" }),
    )
    .await;
    assert_eq!(search_status, StatusCode::OK);
    let hits = results.as_array().unwrap();
    assert!(
        !hits.is_empty(),
        "hybrid search must return at least one result"
    );
    assert_eq!(
        hits[0]["node"]["id"],
        json!("v1"),
        "nearest node should be v1"
    );
}

// P1b: the per-query `oversample` knob must be accepted over REST and must not
// break the rerank path on a quantized+rerank collection (where the over-fetch
// multiplier it controls actually applies). A larger oversample widens the
// exact re-score pool, so top-1 recall must be at least as good as the default.
#[tokio::test]
async fn test_hybrid_search_oversample_knob() {
    let (app, _dir) = make_app();

    // Quantized (sq8) + rerank => the collection carries an f32 rerank sidecar,
    // so `oversample` feeds the RERANK_OVERFETCH multiplier on the fetch path.
    post_json(
        &app,
        "/v1/collection/create",
        json!({ "name": "ovq", "model": "m", "dim": 4, "quant": "sq8", "rerank": true }),
    )
    .await;

    for (id, emb) in [
        ("o1", [1.0, 0.0, 0.0, 0.0]),
        ("o2", [0.0, 1.0, 0.0, 0.0]),
        ("o3", [0.0, 0.0, 1.0, 0.0]),
        ("o4", [0.0, 0.0, 0.0, 1.0]),
    ] {
        post_json(
            &app,
            "/v1/node/add",
            json!({ "id": id, "labels": [], "embedding": emb, "collection": "ovq" }),
        )
        .await;
    }

    let (rebuild_status, _) = post_json(&app, "/v1/bulk/rebuild", json!(null)).await;
    assert_eq!(rebuild_status, StatusCode::OK);

    // Explicit oversample override must be accepted (no 400/deser error) and
    // still return the true nearest (o1) via the widened rerank pool.
    let (status, results) = post_json(
        &app,
        "/v1/search/hybrid",
        json!({
            "query_vector": [0.9, 0.1, 0.0, 0.0],
            "k": 1,
            "collection": "ovq",
            "oversample": 16
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "oversample must be accepted by /v1/search/hybrid"
    );
    let hits = results.as_array().unwrap();
    assert!(!hits.is_empty(), "oversample search must return a result");
    assert_eq!(
        hits[0]["node"]["id"],
        json!("o1"),
        "widened oversample must still surface the true nearest neighbor"
    );
}

#[tokio::test]
async fn test_add_vector_wrong_dim_rejected() {
    let (app, _dir) = make_app();

    // Create collection with dim=4
    post_json(
        &app,
        "/v1/collection/create",
        json!({ "name": "dim4", "model": "m", "dim": 4 }),
    )
    .await;
    // Add a node first
    post_json(&app, "/v1/node/add", json!({ "id": "nd1", "labels": [] })).await;
    // Try to add a 3-dim vector to a 4-dim collection
    let (status, _) = post_json(
        &app,
        "/v1/vector/add",
        json!({ "node_id": "nd1", "collection": "dim4", "embedding": [1.0, 0.0, 0.0] }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "wrong-dim vector must be rejected with 400"
    );
}

#[tokio::test]
async fn test_reason_context_returns_ok() {
    let (app, _dir) = make_app();
    post_json(
        &app,
        "/v1/collection/create",
        json!({ "name": "ctx", "model": "m", "dim": 2 }),
    )
    .await;
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "ctx1", "labels": [], "embedding": [1.0, 0.0], "collection": "ctx" }),
    )
    .await;
    post_json(&app, "/v1/bulk/rebuild", json!(null)).await;

    let (status, _) = post_json(
        &app,
        "/v1/reason/context",
        json!({ "query_vector": [1.0, 0.0], "k": 1, "collection": "ctx" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

// ---------------------------------------------------------------------------
// HQL — body format contract (the documented SDK gotcha)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_hql_raw_json_string_body_succeeds() {
    let (app, _dir) = make_app();
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "hql_fmt_node", "labels": [] }),
    )
    .await;

    // /v1/query/hql expects the body to be a JSON-encoded STRING (not a JSON object).
    // serde_json::to_string("TRAVERSE ...") produces the JSON string literal with surrounding
    // quotes, e.g. `"TRAVERSE FROM hql_fmt_node DEPTH 1 REL DUMMY"` — that is the correct body.
    let hql_body = serde_json::to_string("TRAVERSE FROM hql_fmt_node DEPTH 1 REL DUMMY").unwrap();
    let (status, _) = post_raw(&app, "/v1/query/hql", "application/json", &hql_body).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "HQL endpoint must accept a raw JSON string body"
    );
}

#[tokio::test]
async fn test_hql_traverse_finds_neighbor() {
    let (app, _dir) = make_app();
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "src_hql", "labels": [] }),
    )
    .await;
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "dst_hql", "labels": [] }),
    )
    .await;
    post_json(
        &app,
        "/v1/edge/add",
        json!({ "id": "ehql1", "from": "src_hql", "to": "dst_hql", "rel": "KNOWS" }),
    )
    .await;

    let hql = serde_json::to_string("TRAVERSE FROM src_hql DEPTH 1 REL KNOWS").unwrap();
    let (status, body) = post_raw(&app, "/v1/query/hql", "application/json", &hql).await;
    assert_eq!(status, StatusCode::OK);
    let parsed: Value = serde_json::from_str(&body).unwrap();
    let neighbors = parsed.as_array().unwrap();
    assert_eq!(neighbors.len(), 1);
    assert_eq!(neighbors[0]["node"]["id"], json!("dst_hql"));
}

// ---------------------------------------------------------------------------
// Typed Query IR V1 — primary machine contract
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_query_ir_search_and_traverse() {
    let (app, _dir) = make_app();

    post_json(
        &app,
        "/v1/collection/create",
        json!({ "name": "query-ir", "model": "test", "dim": 2, "metric": "cosine" }),
    )
    .await;
    post_json(
        &app,
        "/v1/node/add",
        json!({
            "id": "query-ir-rest-src",
            "labels": [],
            "embedding": [1.0, 0.0],
            "collection": "query-ir"
        }),
    )
    .await;
    post_json(
        &app,
        "/v1/node/add",
        json!({ "id": "query-ir-rest-dst", "labels": [] }),
    )
    .await;
    post_json(
        &app,
        "/v1/edge/add",
        json!({
            "id": "query-ir-rest-edge",
            "from": "query-ir-rest-src",
            "to": "query-ir-rest-dst",
            "rel": "KNOWS"
        }),
    )
    .await;
    post_json(&app, "/v1/bulk/rebuild", json!({})).await;

    let (search_status, search) = post_json(
        &app,
        "/v1/query/ir",
        json!({
            "contract_version": "query-ir.v1",
            "request_id": "rest-search",
            "operation": {
                "kind": "search",
                "mode": "vector",
                "query_vector": [1.0, 0.0],
                "collection": "query-ir",
                "k": 1
            }
        }),
    )
    .await;
    assert_eq!(search_status, StatusCode::OK);
    assert_eq!(search["data"][0]["node"]["id"], "query-ir-rest-src");

    let (traverse_status, traverse) = post_json(
        &app,
        "/v1/query/ir",
        json!({
            "contract_version": "query-ir.v1",
            "request_id": "rest-traverse",
            "operation": {
                "kind": "traverse",
                "seed_id": "query-ir-rest-src",
                "depth": 1,
                "relations": ["KNOWS"],
                "direction": "out"
            }
        }),
    )
    .await;
    assert_eq!(traverse_status, StatusCode::OK);
    assert_eq!(traverse["data"][0]["node"]["id"], "query-ir-rest-dst");

    let (match_status, matched) = post_json(
        &app,
        "/v1/query/ir",
        json!({
            "contract_version": "query-ir.v1",
            "request_id": "rest-match-path",
            "operation": {
                "kind": "match_path",
                "pattern": {
                    "start": {
                        "var": "a",
                        "props": [{"key": "id", "value": "query-ir-rest-src"}]
                    },
                    "hops": [{
                        "edge": {"rel_type": "KNOWS", "direction": "out"},
                        "node": {"var": "b"}
                    }]
                },
                "limit": 10,
                "return": {
                    "kind": "fields",
                    "fields": [{"var": "a", "field": "id"}, {"var": "b", "field": "id"}]
                }
            }
        }),
    )
    .await;
    assert_eq!(match_status, StatusCode::OK);
    assert_eq!(matched["operation_kind"], "match_path");
    assert_eq!(matched["data"][0]["a.id"], "query-ir-rest-src");
    assert_eq!(matched["data"][0]["b.id"], "query-ir-rest-dst");
}

#[tokio::test]
async fn test_query_ir_validation_error_is_structured() {
    let (app, _dir) = make_app();
    let (status, body) = post_json(
        &app,
        "/v1/query/ir",
        json!({
            "contract_version": "query-ir.v1",
            "request_id": "rest-invalid",
            "unknown": true,
            "operation": {
                "kind": "traverse",
                "seed_id": "missing",
                "depth": 1,
                "relations": ["KNOWS"],
                "direction": "out"
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["category"], "validation");
    assert_eq!(body["error"]["code"], "GENESIS_VALIDATION_ERROR");
    assert_eq!(body["code"], "QUERY_IR_VALIDATION_FAILED");
    assert_eq!(body["error"]["message"], body["message"]);
}

#[tokio::test]
async fn rest_error_categories_are_stable_across_representative_routes() {
    let dir = TempDir::new().unwrap();
    let storage = Storage::open(OpenOptions {
        path: dir.path().to_string_lossy().into_owned(),
        page_cache_mb: Some(16),
        read_only: Some(false),
        vector_dim: Some(2),
        retention: None,
    })
    .unwrap();
    let app = build_router(AppState {
        storage: Arc::new(RwLock::new(storage)),
        api_key: None,
        query_admission: Arc::new(tokio::sync::Semaphore::new(8)),
    });

    // Validation is produced by the JSON request extractor, before engine work.
    let invalid_json = Request::builder()
        .method("POST")
        .uri("/v1/node/add")
        .header("content-type", "application/json")
        .body(Body::from("{"))
        .unwrap();
    let (status, body) = oneshot(&app, invalid_json).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["contract_version"], "genesis.api.errors.v1");
    assert_eq!(body["error"]["category"], "validation");
    assert_eq!(body["error"]["code"], "GENESIS_VALIDATION_ERROR");
    assert!(!body["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .is_empty());

    // Capability selection uses the typed request fields, not diagnostic text.
    let (status, body) = post_json(
        &app,
        "/v1/query/ir",
        json!({
            "contract_version": "query-ir.v1",
            "request_id": "rest-capability",
            "namespace": "tenant-a",
            "operation": {
                "kind": "context",
                "target_id": "missing",
                "tier": "H0"
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["contract_version"], "genesis.api.errors.v1");
    assert_eq!(body["error"]["category"], "capability");
    assert_eq!(body["error"]["code"], "GENESIS_CAPABILITY_UNSUPPORTED");
    assert_eq!(body["code"], "QUERY_CAPABILITY_UNSUPPORTED");

    // Execution-time HQL failures cross the legacy reason-only boundary. The
    // route preserves the diagnostic but uses one safe compatibility mapping
    // instead of deriving a code or status from its text.
    let (status, body) = post_json(
        &app,
        "/v1/query/hql",
        json!({
            "query": "TRAVERSE FROM missing DEPTH 1 REL LINK",
            "budget": { "max_serialized_bytes": 1 }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["contract_version"], "genesis.api.errors.v1");
    assert_eq!(body["error"]["category"], "query");
    assert_eq!(body["error"]["code"], "GENESIS_QUERY_ERROR");
    assert_eq!(body["code"], "QUERY_EXECUTION_FAILED");
    assert_eq!(body["message"], "QUERY_BUDGET_EXCEEDED: reason=bytes");

    // Invalid budgets are checked before execution, so their type is known
    // without examining the diagnostic text.
    let (status, body) = post_json(
        &app,
        "/v1/query/hql",
        json!({
            "query": "TRAVERSE FROM missing DEPTH 1 REL LINK",
            "budget": { "max_result_rows": 0 }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["category"], "validation");
    assert_eq!(body["error"]["code"], "GENESIS_VALIDATION_ERROR");
    assert_eq!(body["code"], "QUERY_BUDGET_INVALID");

    // A transaction frontier mismatch is an explicit conflict response.
    let (status, body) = post_json(
        &app,
        "/v1/transaction/commit",
        json!({
            "transaction_id": "rest-conflict",
            "expected_frontier": 1,
            "relational": [],
            "graph": { "nodes": [], "edges": [] },
            "vectors": []
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["contract_version"], "genesis.api.errors.v1");
    assert_eq!(body["error"]["category"], "conflict");
    assert_eq!(body["error"]["code"], "GENESIS_CONFLICT");
    assert_eq!(body["error"]["message"], "expected frontier conflict");

    // An event whose embedding is incompatible with the configured vector
    // dimension fails semantic verification and is classified as integrity.
    let (status, body) = post_json(
        &app,
        "/v1/consensus/verify",
        json!({
            "Node": {
                "id": "integrity-probe",
                "labels": [],
                "props": {},
                "impact": null,
                "embedding": [1.0, 0.0, 0.0],
                "lang": null,
                "valid_from": "2026-01-01T00:00:00Z",
                "valid_to": null,
                "caused_by": null,
                "expires_at": null,
                "clock": { "time": 0, "peer_id": "test" },
                "collection": null
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["contract_version"], "genesis.api.errors.v1");
    assert_eq!(body["error"]["category"], "integrity");
    assert_eq!(body["error"]["code"], "GENESIS_INTEGRITY_ERROR");
    assert!(!body["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .is_empty());
}

#[tokio::test]
async fn test_query_ir_capabilities_report_partial_v1_support() {
    let (app, _dir) = make_app();
    let (status, body) = get_json(&app, "/v1/query/ir/capabilities").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["contract_version"], "query-ir.v1");
    assert_eq!(body["implementation_status"], "partial");
    assert_eq!(body["operations"]["search"], "implemented");
    assert_eq!(body["operations"]["traverse"], "implemented");
    assert_eq!(body["operations"]["match_path"], "implemented");
    assert_eq!(body["operations"]["context"], "implemented");
    assert_eq!(
        body["operation_details"]["context"]["target_id"],
        "implemented"
    );
    assert_eq!(
        body["operation_details"]["search"]["filters"],
        "unsupported"
    );
    assert_eq!(body["temporal"]["valid_at_selector"], "rfc3339_normalized");
    assert_eq!(
        body["query_correctness"]["filtered_ann"],
        "eligibility_refill"
    );
}

// ---------------------------------------------------------------------------
// Insight surface
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_insight_communities_returns_structure() {
    let (app, _dir) = make_app();
    let (status, body) = get_json(&app, "/v1/insight/communities").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["nodes"].is_array());
    assert!(body["edges"].is_array());
}

#[tokio::test]
async fn test_insight_rebuild_and_gaps() {
    let (app, _dir) = make_app();
    let (rebuild_status, ok) = post_json(&app, "/v1/insight/rebuild", json!(null)).await;
    assert_eq!(rebuild_status, StatusCode::OK);
    assert_eq!(ok["ok"], json!(true));

    let (gaps_status, _) = get_json(&app, "/v1/insight/gaps").await;
    assert_eq!(gaps_status, StatusCode::OK);
}

#[tokio::test]
async fn insight_routes_fail_closed_without_scoped_context() {
    let (app, _dir, storage) = make_app_with_storage();
    {
        let storage = storage.write();
        storage.meta_nodes.insert(
            7,
            SuperNode {
                cluster_id: 7,
                theme: "protected".into(),
                member_count: 1,
                impact: 1.0,
                centroid: vec![0.25, 0.75],
                timestamp: "2026-09-22T00:00:00Z".into(),
                drift: None,
            },
        );
        storage.meta_edges.insert(
            "7:8".into(),
            MetaEdge {
                from_cluster: 7,
                to_cluster: 8,
                weight: 1,
            },
        );
        enable_enforced_policy(&storage);
    }

    let (status, body) = get_json(&app, "/v1/insight/communities").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["category"], "authorization");
    assert_eq!(body["error"]["message"], "ACCESS_CONTEXT_REQUIRED");
    assert!(
        body.get("nodes").is_none(),
        "raw community centroids must not be returned"
    );

    let (status, body) = get_json(&app, "/v1/insight/gaps").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["category"], "authorization");
    assert_eq!(body["error"]["message"], "ACCESS_CONTEXT_REQUIRED");

    let (status, body) = post_json(&app, "/v1/insight/rebuild", json!(null)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["message"], "ACCESS_CONTEXT_REQUIRED");

    let storage = storage.read();
    assert_eq!(
        storage.meta_nodes.get(&7).unwrap().centroid,
        vec![0.25, 0.75]
    );
    assert_eq!(storage.meta_edges.len(), 1);
}

#[tokio::test]
async fn test_insight_drift_endpoint() {
    let (app, _dir) = make_app();
    let (status, body) = get_json(&app, "/v1/insight/drift/0").await;
    assert_eq!(status, StatusCode::OK);
    // Cluster 0 may not exist yet — engine returns empty array, not an error
    assert!(body.is_array(), "drift endpoint must return an array");
}

// ---------------------------------------------------------------------------
// Consensus surface
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_consensus_sign_vote_returns_bytes() {
    let (app, _dir) = make_app();
    let (proposal_status, proposal_id) = post_json(
        &app,
        "/v1/consensus/propose",
        json!({
            "event": {
                "Node": {
                    "id": "sign-vote-probe",
                    "labels": ["USER"],
                    "props": {},
                    "impact": null,
                    "embedding": null,
                    "lang": null,
                    "valid_from": "2026-01-01T00:00:00Z",
                    "valid_to": null,
                    "caused_by": null,
                    "expires_at": null,
                    "clock": { "time": 0, "peer_id": "test" },
                    "collection": null
                }
            },
            "signature": []
        }),
    )
    .await;
    assert_eq!(proposal_status, StatusCode::OK);
    let proposal_id = proposal_id.as_str().unwrap();

    let (status, sig) = post_json(
        &app,
        "/v1/consensus/sign-vote",
        json!({ "proposal_id": proposal_id, "approve": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Returns a byte array (Vec<u8> serialised as JSON array)
    assert!(
        sig.is_array(),
        "sign-vote must return a JSON array of bytes"
    );
    assert!(
        !sig.as_array().unwrap().is_empty(),
        "signature must be non-empty"
    );

    let (export_status, exported) = post_json(
        &app,
        "/v1/consensus/proposal/export",
        json!({ "proposal_id": proposal_id }),
    )
    .await;
    assert_eq!(export_status, StatusCode::OK);
    assert_eq!(exported["proposal_id"], proposal_id);
    assert_eq!(exported["votes"], json!({}));
    assert_eq!(exported["quorum_signatures"], json!({}));
    assert_eq!(exported["committed"], false);

    let (import_status, imported) = post_json(
        &app,
        "/v1/consensus/proposal/import",
        json!({ "proposal": exported }),
    )
    .await;
    assert_eq!(import_status, StatusCode::OK);
    assert_eq!(imported["imported"], true);
}

// ---------------------------------------------------------------------------
// HQL body contract
// ---------------------------------------------------------------------------

/// `/v1/query/hql` must accept BOTH body shapes: the historical raw JSON string
/// (`"TRAVERSE ..."`) and the object form the Python/Go SDKs send
/// (`{"query": "TRAVERSE ..."}`). Pins the contract so neither side drifts.
#[tokio::test]
async fn test_hql_accepts_both_raw_and_wrapped_body() {
    let (app, _dir) = make_app();
    post_json(&app, "/v1/node/add", json!({ "id": "hsrc", "labels": [] })).await;
    post_json(&app, "/v1/node/add", json!({ "id": "hdst", "labels": [] })).await;
    post_json(
        &app,
        "/v1/edge/add",
        json!({ "id": "he1", "from": "hsrc", "to": "hdst", "rel": "LINKS" }),
    )
    .await;

    let hql = "TRAVERSE FROM hsrc DEPTH 1 REL LINKS";

    // Raw JSON string form (legacy / native contract).
    let raw_body = serde_json::to_string(hql).unwrap();
    let (raw_status, _raw) = post_raw(&app, "/v1/query/hql", "application/json", &raw_body).await;
    assert_eq!(
        raw_status,
        StatusCode::OK,
        "raw-string HQL body must be accepted"
    );

    // Wrapped object form ({"query": "..."}) — what the SDKs send.
    let (wrapped_status, _wrapped) =
        post_json(&app, "/v1/query/hql", json!({ "query": hql })).await;
    assert_eq!(
        wrapped_status,
        StatusCode::OK,
        "wrapped {{\"query\": ...}} HQL body must be accepted (SDK contract)"
    );
}

#[tokio::test]
async fn test_hql_body_shapes_preserve_results_and_typed_query_errors() {
    let (app, _dir) = make_app();
    post_json(&app, "/v1/node/add", json!({ "id": "rpsrc", "labels": [] })).await;
    post_json(&app, "/v1/node/add", json!({ "id": "rpdst", "labels": [] })).await;
    post_json(
        &app,
        "/v1/edge/add",
        json!({ "id": "rpe1", "from": "rpsrc", "to": "rpdst", "rel": "LINKS" }),
    )
    .await;

    let hql = "TRAVERSE FROM rpsrc DEPTH 1 REL LINKS";
    let raw_body = serde_json::to_string(hql).unwrap();
    let (raw_status, raw_result) =
        post_raw(&app, "/v1/query/hql", "application/json", &raw_body).await;
    let raw_result: Value = serde_json::from_str(&raw_result).unwrap();
    let (wrapped_status, wrapped_result) =
        post_json(&app, "/v1/query/hql", json!({ "query": hql })).await;
    assert_eq!(raw_status, StatusCode::OK);
    assert_eq!(wrapped_status, StatusCode::OK);
    assert_eq!(raw_result, wrapped_result);

    let (hql_error_status, hql_error) = post_json(
        &app,
        "/v1/query/hql",
        json!({
            "query": hql,
            "budget": { "max_serialized_bytes": 1 }
        }),
    )
    .await;
    assert_eq!(hql_error_status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(hql_error["code"], "QUERY_EXECUTION_FAILED");
    assert_eq!(hql_error["error"]["category"], "query");
    assert_eq!(hql_error["message"], "QUERY_BUDGET_EXCEEDED: reason=bytes");

    let (ir_error_status, ir_error) = post_json(
        &app,
        "/v1/query/ir",
        json!({
            "contract_version": "query-ir.invalid",
            "request_id": "rest-parity-error",
            "operation": {
                "kind": "traverse",
                "seed_id": "rpsrc",
                "depth": 1,
                "relations": ["LINKS"],
                "direction": "out"
            }
        }),
    )
    .await;
    assert_eq!(ir_error_status, StatusCode::BAD_REQUEST);
    assert_eq!(ir_error["code"], "QUERY_IR_VERSION_UNSUPPORTED");
    assert_eq!(ir_error["contract_version"], "genesis.api.errors.v1");
    assert_eq!(ir_error["error"]["category"], "validation");
    assert_eq!(ir_error["error"]["code"], "GENESIS_VALIDATION_ERROR");
    assert!(ir_error["message"]
        .as_str()
        .unwrap()
        .starts_with("QUERY_IR_VERSION_UNSUPPORTED:"));

    // Query IR runtime budget failures remain legacy-code compatible, while
    // status/category/stable code come from the typed query request context.
    let (budget_status, budget_error) = post_json(
        &app,
        "/v1/query/ir",
        json!({
            "contract_version": "query-ir.v1",
            "request_id": "rest-query-budget",
            "budget": { "max_serialized_bytes": 1 },
            "operation": {
                "kind": "traverse",
                "seed_id": "missing",
                "depth": 1,
                "relations": ["LINK"],
                "direction": "out"
            }
        }),
    )
    .await;
    assert_eq!(budget_status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(budget_error["code"], "QUERY_BUDGET_EXCEEDED");
    assert_eq!(budget_error["error"]["category"], "query");
    assert_eq!(budget_error["error"]["code"], "GENESIS_QUERY_ERROR");
}

// ---------------------------------------------------------------------------
// Version surface
// ---------------------------------------------------------------------------

/// `GET /v1/version` reports engine name, package version, and on-disk schema
/// version — the update/version-control surface for clients and ops tooling.
#[tokio::test]
async fn test_version_route_reports_engine_version() {
    let (app, _dir) = make_app();
    let (status, body) = get_json(&app, "/v1/version").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["engine_name"], json!("genesis-block"));
    assert_eq!(
        body["version"],
        json!(env!("CARGO_PKG_VERSION")),
        "REST version must match the compiled CARGO_PKG_VERSION"
    );
    assert!(body["schema_version"].is_number(), "schema_version present");
}

// ---------------------------------------------------------------------------
// Prometheus /metrics (Wave 1.1, ADR--GENESISDB-COMPETITIVE-SUPERIORITY)
// ---------------------------------------------------------------------------

/// `GET /metrics` (root, no `/v1` prefix) must return 200 with a text
/// content-type and must reflect the current node count.
#[tokio::test]
async fn test_metrics_returns_ok_with_node_count() {
    let (app, _dir) = make_app();

    let (status, content_type, body) = get_text(&app, "/metrics").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        content_type.starts_with("text/plain"),
        "metrics content-type must be text/plain-ish, got: {content_type}"
    );
    assert!(
        body.contains("genesisdb_nodes_total 0"),
        "metrics must report 0 nodes on an empty database:\n{body}"
    );

    // Add three nodes, then confirm the gauge reflects the new count.
    for id in ["m1", "m2", "m3"] {
        post_json(&app, "/v1/node/add", json!({ "id": id, "labels": [] })).await;
    }
    let (status2, _, body2) = get_text(&app, "/metrics").await;
    assert_eq!(status2, StatusCode::OK);
    assert!(
        body2.contains("genesisdb_nodes_total 3"),
        "metrics must report 3 nodes after adding three:\n{body2}"
    );
    assert!(
        body2.contains("# HELP genesisdb_nodes_total"),
        "metrics must carry a HELP line for genesisdb_nodes_total"
    );
    assert!(
        body2.contains("# TYPE genesisdb_nodes_total gauge"),
        "metrics must declare genesisdb_nodes_total as a gauge"
    );
}

/// Per-collection metrics (`genesisdb_collection_vectors{collection="..."}`)
/// must appear once a collection exists, labeled with its name.
#[tokio::test]
async fn test_metrics_includes_per_collection_vectors() {
    let (app, _dir) = make_app();

    post_json(
        &app,
        "/v1/collection/create",
        json!({ "name": "metrics_col", "model": "m", "dim": 4 }),
    )
    .await;
    post_json(
        &app,
        "/v1/node/add",
        json!({
            "id": "mc1",
            "labels": [],
            "embedding": [1.0, 0.0, 0.0, 0.0],
            "collection": "metrics_col"
        }),
    )
    .await;

    let (status, _, body) = get_text(&app, "/metrics").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("genesisdb_collections_total 2"),
        "metrics must count the default collection plus the new one:\n{body}"
    );
    assert!(
        body.contains("genesisdb_collection_vectors{collection=\"metrics_col\"} 1"),
        "per-collection vector gauge must appear labeled with the collection name:\n{body}"
    );
    // Sidecar/arena residency gauges (reused from CollectionInfo) must also be present.
    assert!(
        body.contains("genesisdb_collection_sidecar_resident_bytes{collection=\"metrics_col\"}"),
        "sidecar resident bytes gauge must appear per collection:\n{body}"
    );
    assert!(
        body.contains("genesisdb_collection_arena_resident_bytes{collection=\"metrics_col\"}"),
        "arena resident bytes gauge must appear per collection:\n{body}"
    );
}

/// `/metrics` must not require the API key even when one is configured —
/// scrapers should not need the bearer token (matches Qdrant's default).
#[tokio::test]
async fn test_metrics_unauthenticated_even_with_api_key_set() {
    let (app, _dir) = make_app_with_key("s3cr3t");
    let req = Request::builder()
        .method("GET")
        .uri("/metrics")
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "/metrics must be reachable without Authorization even when GENESIS_API_KEY is set"
    );
}

/// Other engine-wide gauges (`genesisdb_index_lag`, `genesisdb_is_rebuilding`,
/// `genesisdb_memory_usage_mb`) must be present and correctly typed.
#[tokio::test]
async fn test_metrics_exposes_index_lag_and_rebuild_gauges() {
    let (app, _dir) = make_app();
    let (status, _, body) = get_text(&app, "/metrics").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("# TYPE genesisdb_index_lag gauge"),
        "genesisdb_index_lag must be declared as a gauge:\n{body}"
    );
    assert!(
        body.contains("# TYPE genesisdb_is_rebuilding gauge"),
        "genesisdb_is_rebuilding must be declared as a gauge:\n{body}"
    );
    assert!(
        body.contains("genesisdb_is_rebuilding 0"),
        "genesisdb_is_rebuilding must be 0 outside of a rebuild:\n{body}"
    );
    assert!(
        body.contains("# TYPE genesisdb_memory_usage_mb gauge"),
        "genesisdb_memory_usage_mb must be declared as a gauge:\n{body}"
    );
}

// ---------------------------------------------------------------------------
// API key middleware
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_no_key_passes_when_api_key_unset() {
    let (app, _dir) = make_app();
    let (status, body) = get_json(&app, "/v1/status").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["open"], json!(true));
}

#[tokio::test]
async fn test_api_key_gate_missing_header_returns_401() {
    let (app, _dir) = make_app_with_key("s3cr3t");
    let req = axum::http::Request::builder()
        .method("GET")
        .uri("/v1/status")
        .body(axum::body::Body::empty())
        .unwrap();
    let (status, _) = oneshot(&app, req).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_api_key_gate_wrong_key_returns_401() {
    let (app, _dir) = make_app_with_key("s3cr3t");
    let req = axum::http::Request::builder()
        .method("GET")
        .uri("/v1/status")
        .header("Authorization", "Bearer wrong-key")
        .body(axum::body::Body::empty())
        .unwrap();
    let (status, _) = oneshot(&app, req).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_api_key_gate_correct_key_passes() {
    let (app, _dir) = make_app_with_key("s3cr3t");
    let req = axum::http::Request::builder()
        .method("GET")
        .uri("/v1/status")
        .header("Authorization", "Bearer s3cr3t")
        .body(axum::body::Body::empty())
        .unwrap();
    let (status, body) = oneshot(&app, req).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["open"], json!(true));
}

// ---------------------------------------------------------------------------
// Route-wiring parity guard
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_all_v1_routes_are_wired() {
    let post_routes = [
        "/v1/bulk/nodes",
        "/v1/bulk/edges",
        "/v1/bulk/rebuild",
        "/v1/batch",
        "/v1/relational/schema",
        "/v1/relational/schema/register",
        "/v1/relational/mutate",
        "/v1/relational/query",
        "/v1/query/hql",
        "/v1/node/add",
        "/v1/node/supersede",
        "/v1/edge/add",
        "/v1/edge/retract",
        "/v1/collection/create",
        "/v1/vector/add",
        "/v1/insight/rebuild",
        "/v1/query",
        "/v1/search/hybrid",
        "/v1/reason/context",
        "/v1/context/retrieve",
        "/v1/consensus/propose",
        "/v1/consensus/vote",
        "/v1/consensus/sign-vote",
        "/v1/consensus/verify",
    ];
    let get_routes = [
        "/v1/collections",
        "/v1/insight/drift/1",
        "/v1/insight/communities",
        "/v1/insight/gaps",
        "/v1/status",
        "/v1/version",
        "/v1/swarm/status",
        "/metrics",
    ];

    let (app, _dir) = make_app();

    for path in post_routes {
        let (status, _) = post_raw(&app, path, "application/json", "{}").await;
        assert_ne!(
            status,
            StatusCode::NOT_FOUND,
            "POST {path} is not wired (404)"
        );
        assert_ne!(
            status,
            StatusCode::METHOD_NOT_ALLOWED,
            "POST {path} wired with wrong method (405)"
        );
    }

    for path in get_routes {
        let (status, _) = get_json(&app, path).await;
        assert_ne!(
            status,
            StatusCode::NOT_FOUND,
            "GET {path} is not wired (404)"
        );
        assert_ne!(
            status,
            StatusCode::METHOD_NOT_ALLOWED,
            "GET {path} wired with wrong method (405)"
        );
    }
}

// ---------------------------------------------------------------------------
// Host check on a keyless server (DNS rebinding)
// ---------------------------------------------------------------------------

async fn status_for_host(
    app: &Router,
    method: &str,
    uri: &str,
    host: Option<&str>,
    key: Option<&str>,
) -> StatusCode {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(host) = host {
        request = request.header("host", host);
    }
    if let Some(key) = key {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    let body = if method == "POST" {
        Body::from(json!({"id": "host-check", "labels": []}).to_string())
    } else {
        Body::empty()
    };
    app.clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn keyless_server_refuses_a_foreign_host() {
    let (app, _dir, storage) = make_app_with_storage();
    let frontier_before = storage.read().stable_frontier();
    for host in [
        "attacker.example",
        "attacker.example:3000",
        "127.0.0.1.attacker.example",
        "localhost.attacker.example:3000",
        "[::2]:3000",
        "127.0.0.1:abc",
        "[::1]attacker.example",
        "",
    ] {
        for (method, uri) in [
            ("GET", "/v1/status"),
            ("POST", "/v1/node/add"),
            ("GET", "/metrics"),
        ] {
            assert_eq!(
                status_for_host(&app, method, uri, Some(host), None).await,
                StatusCode::FORBIDDEN,
                "{method} {uri} with Host {host:?}"
            );
        }
    }
    // A foreign name in the URI authority (HTTP/2) is refused too.
    assert_eq!(
        status_for_host(&app, "GET", "http://attacker.example/v1/status", None, None).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(storage.read().stable_frontier(), frontier_before);
}

#[tokio::test]
async fn keyless_server_accepts_loopback_hosts() {
    let (app, _dir) = make_app();
    for host in [
        None,
        Some("localhost"),
        Some("LOCALHOST:3000"),
        Some("127.0.0.1"),
        Some("127.0.0.1:3000"),
        Some("127.0.0.2:3000"),
        Some("[::1]"),
        Some("[::1]:3000"),
    ] {
        assert_eq!(
            status_for_host(&app, "GET", "/v1/status", host, None).await,
            StatusCode::OK,
            "Host {host:?}"
        );
    }
}

#[tokio::test]
async fn server_with_a_key_accepts_any_host() {
    let (app, _dir) = make_app_with_key("secret");
    assert_eq!(
        status_for_host(
            &app,
            "GET",
            "/v1/status",
            Some("db.internal"),
            Some("secret")
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        status_for_host(&app, "GET", "/v1/status", Some("db.internal"), None).await,
        StatusCode::UNAUTHORIZED
    );
}
