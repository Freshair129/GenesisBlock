use axum::{
    extract::{DefaultBodyLimit, FromRequest, FromRequestParts, Json, Path, Query, State},
    http::{header, request::Parts, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use parking_lot::RwLock;
use serde::de::DeserializeOwned;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::trace::TraceLayer;

use crate::{
    api_error::{ApiErrorCategory, ApiErrorEnvelopeV1, API_ERROR_CONTRACT_V1},
    BatchInput, CollectionInfo, ConsensusProposal, EdgeInput, Event, GenesisTransaction,
    HybridSearchInput, NamedQueryRequest, NodeInput, QueryBudget, QueryInput, QueryIrRequest,
    RelationalMutationBatch, RelationalSchemaPackage, Storage, StudioGraphSceneRequest, SyncPeer,
};

// ---------------------------------------------------------------------------
// App state
// ---------------------------------------------------------------------------

pub const DEFAULT_QUERY_ADMISSION: usize = 8;

#[derive(Clone)]
pub struct AppState {
    pub storage: Arc<RwLock<Storage>>,
    /// When set, every request must carry `Authorization: Bearer <key>`.
    /// Leave `None` (the default) for unauthenticated local-only use.
    pub api_key: Option<String>,
    /// Bounds the number of blocking query jobs admitted to Tokio's blocking
    /// pool. Status/health routes do not acquire this permit.
    pub query_admission: Arc<Semaphore>,
}

// ---------------------------------------------------------------------------
// Local input types (not exposed from the core engine)
// ---------------------------------------------------------------------------

#[derive(serde::Deserialize)]
struct VoteInput {
    pub proposal_id: String,
    pub peer_id: String,
    pub approve: bool,
    pub signature: Vec<u8>,
}

#[derive(serde::Deserialize)]
struct SignVoteInput {
    pub proposal_id: String,
    pub approve: bool,
}

#[derive(serde::Deserialize)]
struct ProposalInput {
    pub event: Event,
    pub signature: Vec<u8>,
}

#[derive(serde::Deserialize)]
struct ProposalExportInput {
    pub proposal_id: String,
}

#[derive(serde::Deserialize)]
struct ProposalImportInput {
    pub proposal: ConsensusProposal,
}

#[derive(serde::Deserialize)]
struct RetractEdgeInput {
    pub id: String,
    pub at: Option<String>,
}

#[derive(serde::Deserialize)]
struct CreateCollectionInput {
    pub name: String,
    pub model: String,
    pub dim: u32,
    pub metric: Option<String>,
    pub quant: Option<String>,
    pub ef_search: Option<u32>,
    pub rerank: Option<bool>,
}

#[derive(serde::Deserialize)]
struct AddVectorInput {
    pub node_id: String,
    pub collection: String,
    pub embedding: Vec<f64>,
}

#[derive(serde::Deserialize)]
struct SupersedeInput {
    pub id: String,
    pub new_props: Option<serde_json::Value>,
    pub caused_by: Option<String>,
}

/// JSON extractor that gives request-shape failures the same machine-readable
/// envelope as errors returned by a route.
struct ApiJson<T>(T);

#[async_trait::async_trait]
impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Send,
{
    type Rejection = Response;

    async fn from_request(
        request: axum::extract::Request,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        match <Json<T> as FromRequest<S>>::from_request(request, state).await {
            Ok(Json(value)) => Ok(Self(value)),
            Err(rejection) => Err(rest_error_response(
                rejection.status(),
                RestErrorCategory::Validation,
                rejection.body_text(),
            )),
        }
    }
}

/// Query-string extractor that normalizes deserialization failures as
/// validation errors without changing the underlying diagnostic.
struct ApiQuery<T>(T);

#[async_trait::async_trait]
impl<S, T> FromRequestParts<S> for ApiQuery<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Send,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match <Query<T> as FromRequestParts<S>>::from_request_parts(parts, state).await {
            Ok(Query(value)) => Ok(Self(value)),
            Err(rejection) => Err(rest_error_response(
                rejection.status(),
                RestErrorCategory::Validation,
                rejection.body_text(),
            )),
        }
    }
}

/// Path-parameter extractor that normalizes malformed parameters as
/// validation errors.
struct ApiPath<T>(T);

#[async_trait::async_trait]
impl<S, T> FromRequestParts<S> for ApiPath<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Send,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match <Path<T> as FromRequestParts<S>>::from_request_parts(parts, state).await {
            Ok(Path(value)) => Ok(Self(value)),
            Err(rejection) => Err(rest_error_response(
                rejection.status(),
                RestErrorCategory::Validation,
                rejection.body_text(),
            )),
        }
    }
}

type RestErrorCategory = ApiErrorCategory;

fn response_from_error_envelope(status: StatusCode, mut error: ApiErrorEnvelopeV1) -> Response {
    error.status = Some(status.as_u16());
    let message = error.message.clone();
    (
        status,
        Json(serde_json::json!({
            "contract_version": API_ERROR_CONTRACT_V1,
            "error": error,
            "message": message
        })),
    )
        .into_response()
}

fn rest_error_response(
    status: StatusCode,
    category: RestErrorCategory,
    message: impl Into<String>,
) -> Response {
    response_from_error_envelope(status, ApiErrorEnvelopeV1::new(category, message))
}

/// Keep the original top-level `code` and `message` fields on endpoints that
/// already returned structured errors. New clients should use `error.*`.
fn rest_error_response_with_legacy(
    status: StatusCode,
    category: RestErrorCategory,
    legacy_code: impl Into<String>,
    message: impl Into<String>,
) -> Response {
    let message = message.into();
    let mut error = ApiErrorEnvelopeV1::new(category, message.clone());
    error.status = Some(status.as_u16());
    (
        status,
        Json(serde_json::json!({
            "contract_version": API_ERROR_CONTRACT_V1,
            "error": error,
            "code": legacy_code.into(),
            "message": message
        })),
    )
        .into_response()
}

fn typed_error_response(status: StatusCode, error: ApiErrorEnvelopeV1) -> Response {
    response_from_error_envelope(status, error)
}

fn storage_write_error_response(
    storage: &Storage,
    fallback_status: StatusCode,
    fallback_category: RestErrorCategory,
    error: impl std::fmt::Display,
) -> Response {
    if storage.recovery_required.load(Ordering::SeqCst) {
        rest_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            RestErrorCategory::Durability,
            error.to_string(),
        )
    } else {
        rest_error_response(fallback_status, fallback_category, error.to_string())
    }
}

fn insight_storage_error_response(storage: &Storage, error: impl std::fmt::Display) -> Response {
    let message = error.to_string();
    if message.starts_with("ACCESS_CONTEXT_REQUIRED") {
        rest_error_response(
            StatusCode::UNAUTHORIZED,
            RestErrorCategory::Authorization,
            message,
        )
    } else {
        storage_write_error_response(
            storage,
            StatusCode::INTERNAL_SERVER_ERROR,
            RestErrorCategory::Integrity,
            message,
        )
    }
}

// ---------------------------------------------------------------------------
// Response shape helpers
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
struct SwarmStatus {
    pub peer_id: String,
    pub logical_clock: u32,
    pub merkle_root: String,
    pub peers: Vec<SyncPeer>,
}

/// Body for `POST /v1/context/retrieve` — mirrors the NAPI `retrieve_context`
/// signature (GRL tiered retrieval), not `HybridSearchInput` (which backs the
/// separate `/v1/reason/context` ranked-context route).
#[derive(serde::Deserialize)]
struct RetrieveContextInput {
    pub target_id: String,
    pub tier: String,
    pub budget: Option<u32>,
    pub fuzzy: Option<bool>,
}

#[derive(serde::Serialize)]
struct ExtendedStatus {
    pub open: bool,
    pub read_only: bool,
    pub page_cache_mb: u32,
    pub node_count: usize,
    pub edge_count: usize,
    pub memory_usage_mb: f64,
    /// Ops/credibility (P2c): engine-global async-indexing backlog
    /// (`Storage::index_lag()`), reported once at the top level. Also mirrored on
    /// each `collections` entry for convenience.
    pub index_lag: u32,
    /// Ops/credibility (P2c): per-collection quant + residency ops. Each entry is
    /// a `CollectionInfo` carrying `quant`, `count`, `sidecar_resident_bytes`
    /// (legacy full-file residency, excluding the decoded-row cache),
    /// `sidecar_cache_bytes`, `sidecar_disk_bytes`, `arena_resident_bytes`,
    /// `arena_allocated_bytes`, `hnsw_vector_bytes`, and `index_lag`.
    pub collections: Vec<CollectionInfo>,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn consensus_propose_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<ProposalInput>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.propose_consensus(input.event, input.signature) {
        Ok(id) => (StatusCode::OK, Json(id)).into_response(),
        Err(e) => rest_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            RestErrorCategory::Internal,
            e.to_string(),
        ),
    }
}

async fn consensus_proposal_export_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<ProposalExportInput>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.export_consensus_proposal(&input.proposal_id) {
        Ok(proposal) => Json(proposal).into_response(),
        Err(error) => rest_error_response(
            StatusCode::NOT_FOUND,
            RestErrorCategory::NotFound,
            error.to_string(),
        ),
    }
}

async fn consensus_proposal_import_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<ProposalImportInput>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.import_consensus_proposal(input.proposal) {
        Ok(()) => Json(serde_json::json!({ "imported": true })).into_response(),
        Err(error) => rest_error_response(
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Validation,
            error.to_string(),
        ),
    }
}

async fn consensus_vote_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<VoteInput>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.submit_vote(
        input.proposal_id,
        input.peer_id,
        input.approve,
        input.signature,
    ) {
        Ok(reached_quorum) => (StatusCode::OK, Json(reached_quorum)).into_response(),
        Err(e) => rest_error_response(
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Validation,
            e.to_string(),
        ),
    }
}

async fn consensus_sign_vote_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<SignVoteInput>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.sign_vote(input.proposal_id, input.approve) {
        Ok(signature) => (StatusCode::OK, Json(signature)).into_response(),
        Err(error) => rest_error_response(
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Validation,
            error.to_string(),
        ),
    }
}

async fn bulk_add_nodes_handler(
    State(state): State<AppState>,
    ApiJson(inputs): ApiJson<Vec<NodeInput>>,
) -> impl IntoResponse {
    let storage = state.storage.write();
    match storage.bulk_add_nodes(inputs) {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => storage_write_error_response(
            &storage,
            StatusCode::INTERNAL_SERVER_ERROR,
            RestErrorCategory::Internal,
            e,
        ),
    }
}

async fn bulk_add_edges_handler(
    State(state): State<AppState>,
    ApiJson(inputs): ApiJson<Vec<EdgeInput>>,
) -> impl IntoResponse {
    let storage = state.storage.write();
    match storage.bulk_add_edges(inputs) {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => storage_write_error_response(
            &storage,
            StatusCode::INTERNAL_SERVER_ERROR,
            RestErrorCategory::Internal,
            e,
        ),
    }
}

async fn rebuild_index_handler(State(state): State<AppState>) -> impl IntoResponse {
    let storage = state.storage.write();
    match storage.rebuild_index_parallel() {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => storage_write_error_response(
            &storage,
            StatusCode::INTERNAL_SERVER_ERROR,
            RestErrorCategory::Integrity,
            e,
        ),
    }
}

/// `Storage::execute_batch` is the core primitive `/v1/bulk/nodes` and
/// `/v1/bulk/edges` are each built on top of internally (mixed nodes+edges in
/// ONE all-or-nothing WAL write / `Event::Batch`) — it previously had no direct
/// REST route (documented gotcha in CLAUDE.md). Mirrors `bulk_add_nodes_handler`'s
/// shape: same error mapping (`INTERNAL_SERVER_ERROR` on a `Result::Err`, since
/// `execute_batch` surfaces both governance and dimension-validation failures
/// through the same `Error` type as `add_node`/`bulk_add_nodes`).
async fn execute_batch_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<BatchInput>,
) -> impl IntoResponse {
    let storage = state.storage.write();
    match storage.execute_batch(input) {
        Ok(output) => (StatusCode::OK, Json(output)).into_response(),
        Err(e) => storage_write_error_response(
            &storage,
            StatusCode::INTERNAL_SERVER_ERROR,
            RestErrorCategory::Internal,
            e,
        ),
    }
}

async fn relational_schema_handler(
    State(state): State<AppState>,
    ApiJson(package): ApiJson<RelationalSchemaPackage>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.register_relational_schema(package) {
        Ok(version) => (StatusCode::OK, Json(version)).into_response(),
        Err(e) => storage_write_error_response(
            &storage,
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Validation,
            e,
        ),
    }
}

async fn relational_schema_get_handler(
    State(state): State<AppState>,
    ApiPath(namespace): ApiPath<String>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.get_relational_schema(&namespace) {
        Ok(Some(package)) => (StatusCode::OK, Json(package)).into_response(),
        Ok(None) => rest_error_response(
            StatusCode::NOT_FOUND,
            RestErrorCategory::NotFound,
            "relational schema not found",
        ),
        Err(e) => rest_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            RestErrorCategory::Internal,
            e.to_string(),
        ),
    }
}

async fn relational_mutate_handler(
    State(state): State<AppState>,
    ApiJson(batch): ApiJson<RelationalMutationBatch>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.apply_relational_batch(batch) {
        Ok(result) => (StatusCode::OK, Json(result)).into_response(),
        Err(e) => storage_write_error_response(
            &storage,
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Conflict,
            e,
        ),
    }
}

async fn relational_query_handler(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<NamedQueryRequest>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.execute_named_query(request) {
        Ok(rows) => (StatusCode::OK, Json(rows)).into_response(),
        Err(e) => rest_error_response(
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Query,
            e.to_string(),
        ),
    }
}

async fn transaction_commit_handler(
    State(state): State<AppState>,
    ApiJson(transaction): ApiJson<GenesisTransaction>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.commit_transaction_contract(transaction) {
        Ok(result) => (StatusCode::OK, Json(result)).into_response(),
        Err(error) => {
            let status = match error.category {
                RestErrorCategory::Validation => StatusCode::BAD_REQUEST,
                RestErrorCategory::Conflict => StatusCode::CONFLICT,
                RestErrorCategory::Durability | RestErrorCategory::Unavailable => {
                    StatusCode::SERVICE_UNAVAILABLE
                }
                RestErrorCategory::Authorization => StatusCode::FORBIDDEN,
                RestErrorCategory::NotFound => StatusCode::NOT_FOUND,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            typed_error_response(status, error)
        }
    }
}

/// WP-1.2 (ADR D2.3): `/v1/frontier` returns BOTH frontiers as an object —
/// `frame` (last durable journal frame; advances on every mutation) and `txn`
/// (last transaction frame; the `expected_frontier` CAS value). Additive JSON:
/// pre-WP-1.2 the body was the bare txn scalar, so SDKs reading the old shape
/// must move to `.txn` (GBP1-noted breaking change).
async fn stable_frontier_handler(State(state): State<AppState>) -> impl IntoResponse {
    let storage = state.storage.read();
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "frame": storage.stable_frontier(),
            "txn": storage.txn_frontier(),
            // WP-1.3 (ADR I6 horizon honesty): the oldest seq still covered
            // by retained history (0 = no fold has discarded any), plus the
            // active retention profile. Additive fields.
            "history_horizon": storage.history_horizon(),
            "retention_profile": storage.retention.as_str(),
        })),
    )
        .into_response()
}

#[derive(serde::Deserialize)]
struct NodeVersionsQuery {
    id: String,
    at_seq: Option<u64>,
}

/// WP-2.1: tx-time version chain for a node id, optional resolve-at-commit.
/// `at_seq` below the history horizon is a client error (`beyond_horizon`,
/// ADR D4 — explicit failure, never silently the current state).
async fn node_versions_handler(
    State(state): State<AppState>,
    ApiQuery(request): ApiQuery<NodeVersionsQuery>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.node_versions(&request.id, request.at_seq) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => rest_error_response(
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Query,
            e.to_string(),
        ),
    }
}

async fn studio_capabilities_handler(State(state): State<AppState>) -> impl IntoResponse {
    let storage = state.storage.read();
    let auth_features = if state.api_key.is_some() {
        vec!["api-key".to_string()]
    } else {
        Vec::new()
    };
    Json(storage.studio_capabilities("remote", auth_features))
}

async fn studio_graph_scene_handler(
    State(state): State<AppState>,
    ApiQuery(request): ApiQuery<StudioGraphSceneRequest>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.studio_graph_scene(request) {
        Ok(scene) => (StatusCode::OK, Json(scene)).into_response(),
        Err(error) => rest_error_response(
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Query,
            error.to_string(),
        ),
    }
}

async fn studio_entity_handler(
    State(state): State<AppState>,
    ApiPath(entity_id): ApiPath<String>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.studio_inspect_entity(&entity_id) {
        Ok(inspection) => (StatusCode::OK, Json(inspection)).into_response(),
        Err(error) => storage_write_error_response(
            &storage,
            StatusCode::NOT_FOUND,
            RestErrorCategory::NotFound,
            error,
        ),
    }
}

async fn studio_read_hql_handler(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<HqlBody>,
) -> impl IntoResponse {
    let _permit = match acquire_query_permit(&state) {
        Some(permit) => permit,
        None => return query_admission_rejected(),
    };
    let (query, budget) = body.into_parts();
    let storage = Arc::clone(&state.storage);
    let result = tokio::task::spawn_blocking(move || {
        let storage = storage.read();
        storage.execute_hql_read_only_with_budget(&query, budget)
    })
    .await;
    match result {
        Ok(Ok(result)) => (StatusCode::OK, Json(result)).into_response(),
        Ok(Err(error)) => rest_error_response(
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Query,
            error.to_string(),
        ),
        Err(error) => blocking_query_failure(error),
    }
}

async fn studio_relational_schemas_handler(State(state): State<AppState>) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.list_relational_schemas() {
        Ok(schemas) => (StatusCode::OK, Json(schemas)).into_response(),
        Err(error) => rest_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            RestErrorCategory::Integrity,
            error.to_string(),
        ),
    }
}

async fn add_node_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<NodeInput>,
) -> impl IntoResponse {
    let storage = state.storage.write();
    match storage.add_node(input) {
        Ok(node) => (StatusCode::OK, Json(node)).into_response(),
        Err(e) => storage_write_error_response(
            &storage,
            StatusCode::INTERNAL_SERVER_ERROR,
            RestErrorCategory::Internal,
            e,
        ),
    }
}

async fn add_edge_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<EdgeInput>,
) -> impl IntoResponse {
    if input.impact.is_some() {
        return rest_error_response_with_legacy(
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Validation,
            "KIMPACT_REMOVED",
            "KIMPACT_REMOVED: store application-owned signals under props and rank above the database",
        );
    }
    let storage = state.storage.write();
    match storage.add_edge(input) {
        Ok(edge) => (StatusCode::OK, Json(edge)).into_response(),
        Err(e) => storage_write_error_response(
            &storage,
            StatusCode::INTERNAL_SERVER_ERROR,
            RestErrorCategory::Internal,
            e,
        ),
    }
}

async fn retract_edge_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<RetractEdgeInput>,
) -> impl IntoResponse {
    let storage = state.storage.write();
    match storage.retract_edge(input.id, input.at) {
        Ok(Some(edge)) => (StatusCode::OK, Json(edge)).into_response(),
        Ok(None) => rest_error_response(
            StatusCode::NOT_FOUND,
            RestErrorCategory::NotFound,
            "edge not found",
        ),
        Err(e) => storage_write_error_response(
            &storage,
            StatusCode::INTERNAL_SERVER_ERROR,
            RestErrorCategory::Internal,
            e,
        ),
    }
}

async fn create_collection_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<CreateCollectionInput>,
) -> impl IntoResponse {
    let storage = state.storage.write();
    match storage.create_collection(
        input.name,
        input.model,
        input.dim,
        input.metric,
        input.quant,
        input.ef_search,
        input.rerank,
    ) {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({"ok": true}))).into_response(),
        Err(e) => storage_write_error_response(
            &storage,
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Validation,
            e,
        ),
    }
}

async fn list_collections_handler(State(state): State<AppState>) -> impl IntoResponse {
    let storage = state.storage.read();
    (StatusCode::OK, Json(storage.list_collections())).into_response()
}

async fn validate_index_coverage_handler(State(state): State<AppState>) -> impl IntoResponse {
    let permit = match acquire_query_permit(&state) {
        Some(permit) => permit,
        None => return query_admission_rejected(),
    };
    let storage = Arc::clone(&state.storage);
    let result = tokio::task::spawn_blocking(move || {
        // Keep admission until the O(n) scan finishes, including if the client
        // disconnects while this blocking job is still running.
        let _permit = permit;
        let storage = storage.read();
        let frontier_before = serde_json::json!({
            "frame": storage.stable_frontier(),
            "txn": storage.txn_frontier(),
        });
        let mut reports = storage.validate_index_coverage()?;
        let frontier_after = serde_json::json!({
            "frame": storage.stable_frontier(),
            "txn": storage.txn_frontier(),
        });
        reports.sort_by(|a, b| a.collection.cmp(&b.collection));
        Ok::<_, crate::Error>(serde_json::json!({
            "frontier_before": frontier_before,
            "frontier_after": frontier_after,
            "reports": reports,
        }))
    })
    .await;
    match result {
        Ok(Ok(report)) => (StatusCode::OK, Json(report)).into_response(),
        Ok(Err(error)) => query_storage_error_response(error),
        Err(error) => blocking_query_failure(error),
    }
}

async fn add_vector_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<AddVectorInput>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.add_vector(input.node_id, input.collection, input.embedding) {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({"ok": true}))).into_response(),
        Err(e) => storage_write_error_response(
            &storage,
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Validation,
            e,
        ),
    }
}

async fn supersede_node_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<SupersedeInput>,
) -> impl IntoResponse {
    let storage = state.storage.write();
    match storage.supersede_node(input.id, input.new_props, input.caused_by) {
        Ok(node) => (StatusCode::OK, Json(node)).into_response(),
        Err(e) => storage_write_error_response(
            &storage,
            StatusCode::INTERNAL_SERVER_ERROR,
            RestErrorCategory::Internal,
            e,
        ),
    }
}

async fn get_meta_history_handler(
    State(state): State<AppState>,
    ApiPath(cluster_id): ApiPath<u32>,
) -> impl IntoResponse {
    let storage = state.storage.read();
    let history = storage.get_meta_history(cluster_id);
    (StatusCode::OK, Json(history)).into_response()
}

async fn insight_communities_handler(State(state): State<AppState>) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.insight_communities() {
        Ok((nodes, edges)) => (
            StatusCode::OK,
            Json(serde_json::json!({ "nodes": nodes, "edges": edges })),
        )
            .into_response(),
        Err(error) => insight_storage_error_response(&storage, error),
    }
}

async fn insight_gaps_handler(State(state): State<AppState>) -> impl IntoResponse {
    let storage = state.storage.read();
    match storage.calculate_structural_gaps() {
        Ok(gaps) => (StatusCode::OK, Json(gaps)).into_response(),
        Err(error) => insight_storage_error_response(&storage, error),
    }
}

async fn insight_rebuild_handler(State(state): State<AppState>) -> impl IntoResponse {
    let storage = state.storage.write();
    match storage.rebuild_community_insights() {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        Err(error) => insight_storage_error_response(&storage, error),
    }
}

/// HQL request body. Accepts both the historical raw-JSON-string form
/// (`"SEARCH ..."`) and the object form the Python/Go SDKs send
/// (`{"query": "SEARCH ..."}`), so neither side has to change. Untagged: serde
/// tries each variant in order.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum HqlBody {
    Raw(String),
    Wrapped {
        query: String,
        #[serde(default)]
        budget: Option<QueryBudget>,
    },
}

impl HqlBody {
    fn into_parts(self) -> (String, Option<QueryBudget>) {
        match self {
            HqlBody::Raw(q) => (q, None),
            HqlBody::Wrapped { query, budget } => (query, budget),
        }
    }
}

fn acquire_query_permit(state: &AppState) -> Option<tokio::sync::OwnedSemaphorePermit> {
    state.query_admission.clone().try_acquire_owned().ok()
}

fn query_admission_rejected() -> Response {
    rest_error_response_with_legacy(
        StatusCode::TOO_MANY_REQUESTS,
        RestErrorCategory::RateLimit,
        "QUERY_ADMISSION_REJECTED",
        "query admission capacity is exhausted",
    )
}

fn blocking_query_failure(error: impl std::fmt::Display) -> Response {
    rest_error_response_with_legacy(
        StatusCode::INTERNAL_SERVER_ERROR,
        RestErrorCategory::Query,
        "QUERY_EXECUTION_FAILED",
        error.to_string(),
    )
}

fn query_storage_error_response(error: impl std::fmt::Display) -> Response {
    // The legacy Storage result carries diagnostics as reason-only errors.
    // Preserve the full diagnostic, but map every untyped query failure to a
    // single safe compatibility code/status instead of parsing that text.
    rest_error_response_with_legacy(
        StatusCode::INTERNAL_SERVER_ERROR,
        RestErrorCategory::Query,
        "QUERY_EXECUTION_FAILED",
        error.to_string(),
    )
}

async fn execute_hql_handler(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<HqlBody>,
) -> impl IntoResponse {
    let _permit = match acquire_query_permit(&state) {
        Some(permit) => permit,
        None => return query_admission_rejected(),
    };
    let (query, budget) = body.into_parts();
    if state.storage.read().is_rebuilding.load(Ordering::SeqCst) {
        return rest_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            RestErrorCategory::Unavailable,
            "Engine is rebuilding index...",
        );
    }
    if let Some(budget) = budget.as_ref() {
        if let Err(error) = budget.validate() {
            return rest_error_response_with_legacy(
                StatusCode::BAD_REQUEST,
                RestErrorCategory::Validation,
                "QUERY_BUDGET_INVALID",
                error.to_string(),
            );
        }
    }
    let storage = Arc::clone(&state.storage);
    let result = tokio::task::spawn_blocking(move || {
        let storage = storage.read();
        storage.execute_hql_with_budget(&query, budget)
    })
    .await;
    match result {
        Ok(Ok(results)) => (StatusCode::OK, Json(results)).into_response(),
        Ok(Err(error)) => query_storage_error_response(error),
        Err(error) => blocking_query_failure(error),
    }
}

fn query_ir_error_response(
    error: impl std::fmt::Display,
    category: RestErrorCategory,
    removed_kimpact: bool,
) -> axum::response::Response {
    let message = error.to_string();
    // Keep the historical top-level code as a compatibility-only alias.
    // Stable category/code and HTTP status are selected from request semantics,
    // never from this reason-only diagnostic.
    let candidate = message.split(':').next().unwrap_or("").to_string();
    let code = if removed_kimpact {
        "KIMPACT_REMOVED".to_string()
    } else if candidate.starts_with("QUERY_") {
        candidate
    } else {
        "QUERY_EXECUTION_FAILED".to_string()
    };
    let status = match category {
        RestErrorCategory::Validation | RestErrorCategory::Capability => StatusCode::BAD_REQUEST,
        RestErrorCategory::Conflict => StatusCode::CONFLICT,
        RestErrorCategory::Durability | RestErrorCategory::Unavailable => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        RestErrorCategory::Authorization => StatusCode::UNAUTHORIZED,
        RestErrorCategory::NotFound => StatusCode::NOT_FOUND,
        RestErrorCategory::RateLimit => StatusCode::TOO_MANY_REQUESTS,
        RestErrorCategory::Query | RestErrorCategory::Integrity | RestErrorCategory::Internal => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
    };
    rest_error_response_with_legacy(status, category, code, message)
}

/// This retired request shape is classified from the typed request envelope,
/// before execution. Error response mapping does not inspect diagnostic text.
fn query_ir_request_uses_removed_kimpact(request: &serde_json::Value) -> bool {
    let Some(operation) = request.get("operation") else {
        return false;
    };
    operation.get("alpha").is_some()
        || operation
            .get("mode")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|mode| mode == "hybrid")
}

/// Detects only the unsupported operations declared by the capability
/// manifest. Category selection is based on the request contract, never on an
/// engine error string.
fn query_ir_request_uses_unsupported_capability(request: &serde_json::Value) -> bool {
    if request
        .get("contract_version")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|version| version != "query-ir.v1")
        || request
            .get("namespace")
            .is_some_and(|namespace| !namespace.is_null())
    {
        return true;
    }

    let operation = match request.get("operation") {
        Some(operation) => operation,
        None => return false,
    };
    let kind = operation
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let temporal = request.get("temporal");
    let has_temporal_selector = temporal.is_some_and(|value| {
        value
            .get("valid_at")
            .is_some_and(|selector| !selector.is_null())
            || value
                .get("tx_as_of")
                .is_some_and(|selector| !selector.is_null())
    });

    match kind {
        "search" => {
            operation
                .get("filters")
                .is_some_and(|filters| !filters.is_null())
                || operation
                    .get("mode")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|mode| mode == "lexical")
        }
        "context" => {
            operation
                .get("query_vector")
                .is_some_and(|vector| !vector.is_null())
                || has_temporal_selector
        }
        "match_path" => temporal
            .and_then(|value| value.get("tx_as_of"))
            .is_some_and(|selector| !selector.is_null()),
        "relational_named_query" => true,
        _ => false,
    }
}

fn query_ir_error_category(request: &serde_json::Value) -> RestErrorCategory {
    // Use the same typed request contract as the core to classify malformed
    // Query IR shapes without inspecting its reason-only error text.
    let typed_request = match serde_json::from_value::<QueryIrRequest>(request.clone()) {
        Ok(request) => request,
        Err(_) => return RestErrorCategory::Validation,
    };
    if typed_request.contract_version != crate::QUERY_IR_V1
        || typed_request.request_id.trim().is_empty()
    {
        RestErrorCategory::Validation
    } else if typed_request.namespace.is_some() {
        RestErrorCategory::Capability
    } else if typed_request
        .budget
        .as_ref()
        .is_some_and(|budget| budget.validate().is_err())
    {
        RestErrorCategory::Validation
    } else if query_ir_request_uses_unsupported_capability(request) {
        RestErrorCategory::Capability
    } else if query_ir_operation_has_invalid_input(&typed_request.operation) {
        RestErrorCategory::Validation
    } else {
        RestErrorCategory::Query
    }
}

fn query_ir_pattern_field_is_invalid(field: &crate::QueryIrPatternField) -> bool {
    field.var.trim().is_empty()
        || field.field.as_deref().is_some_and(|raw| {
            let normalized = raw.to_ascii_lowercase();
            !matches!(
                normalized.as_str(),
                "id" | "label" | "score" | "depth" | "recorded_at"
            ) && normalized
                .strip_prefix("prop.")
                .is_none_or(|property| property.is_empty())
        })
}

fn query_ir_node_pattern_is_invalid(node: &crate::QueryIrNodePattern) -> bool {
    node.var
        .as_deref()
        .is_some_and(|value| value.trim().is_empty())
        || node
            .label
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
        || node
            .props
            .iter()
            .any(|property| property.key.trim().is_empty())
}

fn query_ir_edge_pattern_is_invalid(edge: &crate::QueryIrEdgePattern) -> bool {
    edge.var
        .as_deref()
        .is_some_and(|value| value.trim().is_empty())
        || edge
            .rel_type
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
}

fn query_ir_operation_has_invalid_input(operation: &crate::QueryIrOperation) -> bool {
    match operation {
        crate::QueryIrOperation::Search {
            target_id,
            query_vector,
            k,
            alpha,
            mode,
            ef_search,
            oversample,
            ..
        } => {
            *k == 0
                || *k > crate::QUERY_IR_MAX_K
                || alpha.is_some()
                || matches!(mode, crate::QueryIrSearchMode::Hybrid)
                || ef_search.as_ref().is_some_and(|value| *value == 0)
                || oversample.as_ref().is_some_and(|value| *value == 0)
                || target_id.is_some() == query_vector.is_some()
                || query_vector.as_ref().is_some_and(|vector| {
                    vector.is_empty() || vector.iter().any(|v| !v.is_finite())
                })
        }
        crate::QueryIrOperation::Traverse {
            seed_id,
            depth,
            relations,
            ..
        } => {
            seed_id.trim().is_empty()
                || *depth == 0
                || *depth > crate::QUERY_IR_MAX_DEPTH
                || relations.is_empty()
                || relations.iter().any(|relation| relation.trim().is_empty())
        }
        crate::QueryIrOperation::Context {
            target_id,
            tier,
            budget,
            ..
        } => {
            target_id
                .as_deref()
                .is_none_or(|target| target.trim().is_empty())
                || !matches!(
                    tier.as_str(),
                    "H0" | "H1" | "H2" | "H3" | "H4" | "H5" | "H6"
                )
                || budget.as_ref().is_some_and(|value| *value == 0)
        }
        crate::QueryIrOperation::MatchPath {
            pattern,
            limit,
            where_preds,
            order_by,
            ret,
        } => {
            *limit == 0
                || query_ir_node_pattern_is_invalid(&pattern.start)
                || pattern.hops.iter().any(|hop| {
                    query_ir_edge_pattern_is_invalid(&hop.edge)
                        || query_ir_node_pattern_is_invalid(&hop.node)
                })
                || where_preds
                    .iter()
                    .any(|predicate| query_ir_pattern_field_is_invalid(&predicate.field))
                || order_by
                    .as_ref()
                    .is_some_and(|order| query_ir_pattern_field_is_invalid(&order.field))
                || ret.as_ref().is_some_and(|value| match value {
                    crate::QueryIrPatternReturn::All => false,
                    crate::QueryIrPatternReturn::Fields { fields } => {
                        fields.iter().any(query_ir_pattern_field_is_invalid)
                    }
                })
        }
    }
}

async fn execute_query_ir_handler(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<serde_json::Value>,
) -> impl IntoResponse {
    let _permit = match acquire_query_permit(&state) {
        Some(permit) => permit,
        None => return query_admission_rejected(),
    };
    if state.storage.read().is_rebuilding.load(Ordering::SeqCst) {
        return rest_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            RestErrorCategory::Unavailable,
            "Engine is rebuilding index...",
        );
    }
    let removed_kimpact = query_ir_request_uses_removed_kimpact(&request);
    let error_category = query_ir_error_category(&request);
    let storage = Arc::clone(&state.storage);
    let result = tokio::task::spawn_blocking(move || {
        let storage = storage.read();
        storage.execute_query_ir_json(request)
    })
    .await;
    match result {
        Ok(Ok(response)) => (StatusCode::OK, Json(response)).into_response(),
        Ok(Err(error)) => query_ir_error_response(error, error_category, removed_kimpact),
        Err(error) => blocking_query_failure(error),
    }
}

async fn query_ir_capabilities_handler(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.storage.read().query_ir_capabilities())
}

/// `POST /v1/query` — filter edges by `from`/`to`, bitemporal **current-view
/// by default**: retracted edges (`/v1/edge/retract`) and edges whose
/// endpoint node has been superseded (`/v1/node/supersede`) out of view are
/// excluded, same visibility rule `TRAVERSE`/`neighbors` use (see
/// `Storage::query` for the exact semantics). Two optional body fields
/// change that, backward-compatibly (absent = current view, unchanged from
/// before this endpoint enforced visibility):
///   - `as_of` (RFC3339 timestamp): time-travel — evaluate visibility at that
///     point in time instead of "now".
///   - `include_invalid: true`: escape hatch that restores the historical
///     raw-scan behavior, surfacing retracted/superseded edges too.
async fn query_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<QueryInput>,
) -> impl IntoResponse {
    let _permit = match acquire_query_permit(&state) {
        Some(permit) => permit,
        None => return query_admission_rejected(),
    };
    if state.storage.read().is_rebuilding.load(Ordering::SeqCst) {
        return rest_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            RestErrorCategory::Unavailable,
            "Engine is rebuilding index...",
        );
    }
    let storage = Arc::clone(&state.storage);
    let result = tokio::task::spawn_blocking(move || storage.read().query(input)).await;
    match result {
        Ok(Ok(results)) => (StatusCode::OK, Json(results)).into_response(),
        Ok(Err(error)) => query_storage_error_response(error),
        Err(error) => blocking_query_failure(error),
    }
}

async fn hybrid_search_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<HybridSearchInput>,
) -> impl IntoResponse {
    if input.alpha.is_some() {
        return rest_error_response_with_legacy(
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Validation,
            "KIMPACT_REMOVED",
            "KIMPACT_REMOVED: alpha-based ranking was removed; use vector relevance or application-owned ranking",
        );
    }
    let _permit = match acquire_query_permit(&state) {
        Some(permit) => permit,
        None => return query_admission_rejected(),
    };
    if state.storage.read().is_rebuilding.load(Ordering::SeqCst) {
        return rest_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            RestErrorCategory::Unavailable,
            "Engine is rebuilding index...",
        );
    }
    let storage = Arc::clone(&state.storage);
    let result = tokio::task::spawn_blocking(move || storage.read().hybrid_search(input)).await;
    match result {
        Ok(Ok(results)) => (StatusCode::OK, Json(results)).into_response(),
        Ok(Err(error)) => query_storage_error_response(error),
        Err(error) => blocking_query_failure(error),
    }
}

async fn ranked_context_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<HybridSearchInput>,
) -> impl IntoResponse {
    if input.alpha.is_some() {
        return rest_error_response_with_legacy(
            StatusCode::BAD_REQUEST,
            RestErrorCategory::Validation,
            "KIMPACT_REMOVED",
            "KIMPACT_REMOVED: alpha-based ranking was removed; use vector relevance or application-owned ranking",
        );
    }
    let _permit = match acquire_query_permit(&state) {
        Some(permit) => permit,
        None => return query_admission_rejected(),
    };
    if state.storage.read().is_rebuilding.load(Ordering::SeqCst) {
        return rest_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            RestErrorCategory::Unavailable,
            "Engine is rebuilding index...",
        );
    }
    let storage = Arc::clone(&state.storage);
    let result = tokio::task::spawn_blocking(move || storage.read().hybrid_search(input)).await;
    match result {
        Ok(Ok(results)) => (StatusCode::OK, Json(results)).into_response(),
        Ok(Err(error)) => query_storage_error_response(error),
        Err(error) => blocking_query_failure(error),
    }
}

async fn retrieve_context_handler(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<RetrieveContextInput>,
) -> impl IntoResponse {
    let _permit = match acquire_query_permit(&state) {
        Some(permit) => permit,
        None => return query_admission_rejected(),
    };
    if state.storage.read().is_rebuilding.load(Ordering::SeqCst) {
        return rest_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            RestErrorCategory::Unavailable,
            "Engine is rebuilding index...",
        );
    }
    let storage = Arc::clone(&state.storage);
    let result = tokio::task::spawn_blocking(move || {
        storage.read().retrieve_context(
            &input.target_id,
            &input.tier,
            input.budget,
            input.fuzzy.unwrap_or(false),
        )
    })
    .await;
    match result {
        Ok(Ok(pkg)) => (StatusCode::OK, Json(pkg)).into_response(),
        Ok(Err(error)) => query_storage_error_response(error),
        Err(error) => blocking_query_failure(error),
    }
}

async fn swarm_status_handler(State(state): State<AppState>) -> impl IntoResponse {
    let storage = state.storage.read();
    let status = SwarmStatus {
        peer_id: storage.local_peer_id.clone(),
        logical_clock: storage.get_logical_clock(),
        merkle_root: storage.get_merkle_root(),
        peers: storage.peers.iter().map(|e| e.value().clone()).collect(),
    };
    Json(status)
}

async fn status_handler(State(state): State<AppState>) -> impl IntoResponse {
    let storage = state.storage.read();
    let base = storage.status_sync();
    let status = ExtendedStatus {
        open: base.open,
        read_only: base.read_only,
        page_cache_mb: base.page_cache_mb,
        node_count: storage.nodes.len(),
        edge_count: storage.edges.len(),
        memory_usage_mb: {
            // Vector arenas: actual bytes (f32=4B/elem, SQ8=1B/elem, BQ=1bit/elem).
            let vec_bytes: usize = storage
                .collections
                .iter()
                .map(|c| c.value().arena.read().byte_size())
                .sum();
            // Rough estimates for node/edge heap (props map + DashMap overhead).
            let node_bytes = storage.nodes.len() * 512;
            let edge_bytes = storage.edges.len() * 256;
            (vec_bytes + node_bytes + edge_bytes) as f64 / 1024.0 / 1024.0
        },
        index_lag: storage.index_lag(),
        collections: storage.list_collections(),
    };
    Json(status)
}

/// Engine version + schema version + stable name. Lets clients and ops tooling
/// query the running version (and on-disk schema version) to decide whether an
/// update is needed. Static — no engine state required.
async fn version_handler() -> impl IntoResponse {
    Json(serde_json::json!({
        "engine_name": crate::ENGINE_NAME,
        "version": crate::ENGINE_VERSION,
        "schema_version": crate::SCHEMA_VERSION,
    }))
}

// ---------------------------------------------------------------------------
// Prometheus /metrics (Wave 1.1, ADR--GENESISDB-COMPETITIVE-SUPERIORITY)
// ---------------------------------------------------------------------------

/// Escape a label value per the Prometheus text-format spec: backslash and
/// double-quote must be backslash-escaped, and a literal newline must become
/// `\n`. Collection names are user-supplied, so this is not just defense in
/// depth — an unescaped quote in a name would break the exposition format.
fn escape_label_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            _ => out.push(c),
        }
    }
    out
}

/// Render the engine's current state as Prometheus/OpenMetrics text-format
/// exposition. Hand-rolled (no `prometheus` crate dependency) — the format is
/// a handful of `# HELP` / `# TYPE` lines followed by `metric{labels} value`,
/// which is trivial to emit directly from `Storage`'s existing status surface
/// (the same fields `/v1/status` and `list_collections()` already expose).
fn render_metrics(storage: &Storage) -> String {
    let mut out = String::new();

    let node_count = storage.nodes.len();
    let edge_count = storage.edges.len();
    let collections = storage.list_collections();
    let index_lag = storage.index_lag();
    let is_rebuilding = storage.is_rebuilding.load(Ordering::SeqCst);
    let memory_usage_mb: f64 = {
        let vec_bytes: usize = storage
            .collections
            .iter()
            .map(|c| c.value().arena.read().byte_size())
            .sum();
        let node_bytes = storage.nodes.len() * 512;
        let edge_bytes = storage.edges.len() * 256;
        (vec_bytes + node_bytes + edge_bytes) as f64 / 1024.0 / 1024.0
    };

    out.push_str("# HELP genesisdb_nodes_total Total number of nodes currently stored.\n");
    out.push_str("# TYPE genesisdb_nodes_total gauge\n");
    out.push_str(&format!("genesisdb_nodes_total {}\n", node_count));

    out.push_str("# HELP genesisdb_edges_total Total number of edges currently stored.\n");
    out.push_str("# TYPE genesisdb_edges_total gauge\n");
    out.push_str(&format!("genesisdb_edges_total {}\n", edge_count));

    out.push_str("# HELP genesisdb_collections_total Total number of vector collections.\n");
    out.push_str("# TYPE genesisdb_collections_total gauge\n");
    out.push_str(&format!(
        "genesisdb_collections_total {}\n",
        collections.len()
    ));

    out.push_str(
        "# HELP genesisdb_index_lag Async HNSW indexing backlog (vectors staged but not yet indexed).\n",
    );
    out.push_str("# TYPE genesisdb_index_lag gauge\n");
    out.push_str(&format!("genesisdb_index_lag {}\n", index_lag));

    out.push_str(
        "# HELP genesisdb_memory_usage_mb Legacy logical estimate for vector arenas, nodes, and edges in megabytes; excludes HNSW and caches and is not process RSS.\n",
    );
    out.push_str("# TYPE genesisdb_memory_usage_mb gauge\n");
    out.push_str(&format!("genesisdb_memory_usage_mb {}\n", memory_usage_mb));

    out.push_str(
        "# HELP genesisdb_is_rebuilding Whether the engine is currently rebuilding its vector index (1) or not (0).\n",
    );
    out.push_str("# TYPE genesisdb_is_rebuilding gauge\n");
    out.push_str(&format!(
        "genesisdb_is_rebuilding {}\n",
        if is_rebuilding { 1 } else { 0 }
    ));

    out.push_str("# HELP genesisdb_collection_vectors Number of vectors stored in a collection.\n");
    out.push_str("# TYPE genesisdb_collection_vectors gauge\n");
    for c in &collections {
        out.push_str(&format!(
            "genesisdb_collection_vectors{{collection=\"{}\"}} {}\n",
            escape_label_value(&c.name),
            c.count
        ));
    }

    out.push_str(
        "# HELP genesisdb_collection_sidecar_resident_bytes Legacy full-file sidecar residency, zero for positioned-read backing; excludes the separately reported decoded-row cache.\n",
    );
    out.push_str("# TYPE genesisdb_collection_sidecar_resident_bytes gauge\n");
    for c in &collections {
        out.push_str(&format!(
            "genesisdb_collection_sidecar_resident_bytes{{collection=\"{}\"}} {}\n",
            escape_label_value(&c.name),
            c.sidecar_resident_bytes
        ));
    }

    out.push_str(
        "# HELP genesisdb_collection_sidecar_disk_bytes On-disk bytes of a collection's exact-f32 rerank sidecar.\n",
    );
    out.push_str("# TYPE genesisdb_collection_sidecar_disk_bytes gauge\n");
    for c in &collections {
        out.push_str(&format!(
            "genesisdb_collection_sidecar_disk_bytes{{collection=\"{}\"}} {}\n",
            escape_label_value(&c.name),
            c.sidecar_disk_bytes
        ));
    }

    out.push_str(
        "# HELP genesisdb_collection_arena_resident_bytes Legacy logical vector payload bytes; overlaps arena_allocated_bytes and is not physical RSS.\n",
    );
    out.push_str("# TYPE genesisdb_collection_arena_resident_bytes gauge\n");
    for c in &collections {
        out.push_str(&format!(
            "genesisdb_collection_arena_resident_bytes{{collection=\"{}\"}} {}\n",
            escape_label_value(&c.name),
            c.arena_resident_bytes
        ));
    }

    out.push_str("# HELP genesisdb_collection_sidecar_cache_bytes Allocated decoded-row payload in the bounded cache, excluding containers and caller copies.\n");
    out.push_str("# TYPE genesisdb_collection_sidecar_cache_bytes gauge\n");
    for c in &collections {
        out.push_str(&format!(
            "genesisdb_collection_sidecar_cache_bytes{{collection=\"{}\"}} {}\n",
            escape_label_value(&c.name),
            c.sidecar_cache_bytes
        ));
    }
    out.push_str("# HELP genesisdb_collection_arena_allocated_bytes Vector Vec capacity bytes including spare capacity; overlaps arena_resident_bytes and is not physical RSS.\n");
    out.push_str("# TYPE genesisdb_collection_arena_allocated_bytes gauge\n");
    for c in &collections {
        out.push_str(&format!(
            "genesisdb_collection_arena_allocated_bytes{{collection=\"{}\"}} {}\n",
            escape_label_value(&c.name),
            c.arena_allocated_bytes
        ));
    }
    out.push_str("# HELP genesisdb_collection_hnsw_vector_bytes HNSW vector payload lower bound only; excludes graph, point, table, and allocator overhead.\n");
    out.push_str("# TYPE genesisdb_collection_hnsw_vector_bytes gauge\n");
    for c in &collections {
        out.push_str(&format!(
            "genesisdb_collection_hnsw_vector_bytes{{collection=\"{}\"}} {}\n",
            escape_label_value(&c.name),
            c.hnsw_vector_bytes
        ));
    }
    out
}

/// `GET /metrics` — Prometheus/OpenMetrics text-format exposition, at the
/// conventional root path (no `/v1` prefix; Prometheus scrapers default to
/// `/metrics` at root). Intentionally mounted OUTSIDE the `api_key_guard`
/// layer (see `build_router`): the payload is operational counts only, no row
/// data, matching Qdrant's default of an unauthenticated `/metrics` endpoint.
/// If you later need to gate this behind the API key (e.g. to avoid leaking
/// even node/edge counts), move its `.route(...)` above the guard layer in
/// `build_router` instead of merging it in afterward.
async fn metrics_handler(State(state): State<AppState>) -> impl IntoResponse {
    let storage = state.storage.read();
    let body = render_metrics(&storage);
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; version=0.0.4")],
        body,
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// Router builder — shared by main.rs and integration tests
// ---------------------------------------------------------------------------

pub fn build_router(state: AppState) -> Router {
    let guarded = Router::new()
        .route("/v1/bulk/nodes", post(bulk_add_nodes_handler))
        .route("/v1/bulk/edges", post(bulk_add_edges_handler))
        .route("/v1/bulk/rebuild", post(rebuild_index_handler))
        .route("/v1/batch", post(execute_batch_handler))
        .route("/v1/relational/schema", post(relational_schema_handler))
        .route(
            "/v1/relational/schema/register",
            post(relational_schema_handler),
        )
        .route(
            "/v1/relational/schema/:namespace",
            get(relational_schema_get_handler),
        )
        .route("/v1/relational/mutate", post(relational_mutate_handler))
        .route("/v1/relational/query", post(relational_query_handler))
        .route("/v1/transaction/commit", post(transaction_commit_handler))
        .route("/v1/frontier", get(stable_frontier_handler))
        .route("/v1/node/versions", get(node_versions_handler))
        .route("/v1/studio/capabilities", get(studio_capabilities_handler))
        .route("/v1/studio/graph", get(studio_graph_scene_handler))
        .route("/v1/studio/entity/:entity_id", get(studio_entity_handler))
        .route(
            "/v1/studio/query/read",
            post(studio_read_hql_handler).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/v1/studio/relational/schemas",
            get(studio_relational_schemas_handler),
        )
        // HQL is a query string; cap the body at 256 KiB so a malformed/huge
        // request can't force a large allocation (defense-in-depth — the bulk
        // routes that legitimately carry embeddings keep the default limit).
        .route(
            "/v1/query/hql",
            post(execute_hql_handler).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/v1/query/ir",
            post(execute_query_ir_handler).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/v1/query/ir/capabilities",
            get(query_ir_capabilities_handler),
        )
        .route("/v1/node/add", post(add_node_handler))
        .route("/v1/node/supersede", post(supersede_node_handler))
        .route("/v1/edge/add", post(add_edge_handler))
        .route("/v1/edge/retract", post(retract_edge_handler))
        .route("/v1/collection/create", post(create_collection_handler))
        .route("/v1/collections", get(list_collections_handler))
        .route(
            "/v1/index/coverage/validate",
            post(validate_index_coverage_handler),
        )
        .route("/v1/vector/add", post(add_vector_handler))
        .route(
            "/v1/insight/drift/:cluster_id",
            get(get_meta_history_handler),
        )
        .route("/v1/insight/communities", get(insight_communities_handler))
        .route("/v1/insight/gaps", get(insight_gaps_handler))
        .route("/v1/insight/rebuild", post(insight_rebuild_handler))
        .route("/v1/query", post(query_handler))
        .route("/v1/search/hybrid", post(hybrid_search_handler))
        .route("/v1/reason/context", post(ranked_context_handler))
        .route("/v1/context/retrieve", post(retrieve_context_handler))
        .route("/v1/status", get(status_handler))
        .route("/v1/version", get(version_handler))
        .route("/v1/swarm/status", get(swarm_status_handler))
        .route("/v1/consensus/propose", post(consensus_propose_handler))
        .route(
            "/v1/consensus/proposal/export",
            post(consensus_proposal_export_handler),
        )
        .route(
            "/v1/consensus/proposal/import",
            post(consensus_proposal_import_handler),
        )
        .route("/v1/consensus/vote", post(consensus_vote_handler))
        .route("/v1/consensus/sign-vote", post(consensus_sign_vote_handler))
        .layer(TraceLayer::new_for_http())
        .layer(cors_layer())
        // API key guard runs after CORS (so OPTIONS preflight is never blocked)
        // but before the body-limit layer (so we don't waste I/O on unauthorized
        // bodies).
        .layer(middleware::from_fn_with_state(state.clone(), api_key_guard))
        .with_state(state.clone());

    // `GET /metrics` (root, no `/v1` prefix — Prometheus convention). Merged in
    // AFTER the guarded router above has its `api_key_guard` layer applied, so
    // this route does NOT go through that middleware: `Router::layer` only
    // affects routes already registered at the time it's called, and `.merge`
    // combines two independent routers rather than nesting one inside the
    // other's middleware stack. Scrapers can hit `/metrics` unauthenticated —
    // matches Qdrant's default (its `/metrics` carries no row data, only
    // operational counts, so this is not a data-exposure regression).
    let metrics_router = Router::new()
        .route("/metrics", get(metrics_handler))
        .with_state(state);

    guarded
        .merge(metrics_router)
        // 64 MB hard cap on all request bodies; bulk endpoints stay well under.
        .layer(RequestBodyLimitLayer::new(64 * 1024 * 1024))
}

/// Reject requests missing a valid `Authorization: Bearer <key>` header when
/// `GENESIS_API_KEY` was set at startup (stored in `AppState.api_key`).
/// No-ops when `api_key` is `None` — safe for unauthenticated local use.
async fn api_key_guard(
    State(state): State<AppState>,
    req: axum::extract::Request,
    next: Next,
) -> impl IntoResponse {
    if let Some(ref expected) = state.api_key {
        let authorized = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(|token| bool::from(token.as_bytes().ct_eq(expected.as_bytes())))
            .unwrap_or(false);
        if !authorized {
            return rest_error_response(
                StatusCode::UNAUTHORIZED,
                RestErrorCategory::Authorization,
                "Unauthorized",
            );
        }
    }
    next.run(req).await
}

/// Build a CORS layer.
///
/// Default: allow only localhost origins (safe for embedded / dev use).
/// Set `GENESIS_CORS_ORIGIN=*` to restore permissive mode for hosted deployments
/// where you want browser access from any origin.
fn cors_layer() -> CorsLayer {
    cors_layer_from(std::env::var("GENESIS_CORS_ORIGIN").ok().as_deref())
}

/// A value that is not a valid header falls back to the localhost-only layer:
/// this never panics and never widens access. The server rejects such a value
/// at startup through [`validate_cors_origin`].
fn cors_layer_from(origin: Option<&str>) -> CorsLayer {
    if origin == Some("*") {
        return CorsLayer::permissive();
    }
    let allowed = match origin.and_then(|value| value.parse::<HeaderValue>().ok()) {
        Some(exact) => AllowOrigin::exact(exact),
        None => AllowOrigin::predicate(|origin: &HeaderValue, _| {
            let b = origin.as_bytes();
            b.starts_with(b"http://localhost:") || b.starts_with(b"http://127.0.0.1:")
        }),
    };
    CorsLayer::new()
        .allow_origin(allowed)
        .allow_methods(tower_http::cors::Any)
        .allow_headers(tower_http::cors::Any)
}

/// Check a `GENESIS_CORS_ORIGIN` value: `*`, or a valid header value.
pub fn validate_cors_origin(value: &str) -> Result<(), String> {
    if value == "*" || value.parse::<HeaderValue>().is_ok() {
        Ok(())
    } else {
        Err("GENESIS_CORS_ORIGIN is not a valid header value".to_string())
    }
}

#[cfg(test)]
mod error_contract_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tempfile::TempDir;
    use tower::ServiceExt;

    fn test_app() -> (TempDir, Router) {
        let directory = TempDir::new().unwrap();
        let storage = Storage::open(crate::OpenOptions {
            path: directory.path().to_string_lossy().into_owned(),
            page_cache_mb: Some(16),
            read_only: Some(false),
            vector_dim: Some(2),
            retention: None,
        })
        .unwrap();
        let app = build_router(AppState {
            storage: Arc::new(RwLock::new(storage)),
            api_key: None,
            query_admission: Arc::new(Semaphore::new(DEFAULT_QUERY_ADMISSION)),
        });
        (directory, app)
    }

    async fn assert_kimpact_validation(app: Router, uri: &str, body: &str) {
        let request = Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["error"]["category"], "validation");
        assert_eq!(body["error"]["code"], "GENESIS_VALIDATION_ERROR");
        assert_eq!(body["error"]["status"], 400);
        assert_eq!(body["code"], "KIMPACT_REMOVED");
        assert!(body["message"]
            .as_str()
            .unwrap_or_default()
            .contains("KIMPACT_REMOVED"));
    }

    #[tokio::test]
    async fn recovery_required_write_returns_durability_envelope() {
        let directory = TempDir::new().unwrap();
        let storage = Storage::open(crate::OpenOptions {
            path: directory.path().to_string_lossy().into_owned(),
            page_cache_mb: Some(16),
            read_only: Some(false),
            vector_dim: Some(2),
            retention: None,
        })
        .unwrap();
        storage.recovery_required.store(true, Ordering::SeqCst);
        let app = build_router(AppState {
            storage: Arc::new(RwLock::new(storage)),
            api_key: None,
            query_admission: Arc::new(Semaphore::new(DEFAULT_QUERY_ADMISSION)),
        });

        let request = Request::builder()
            .method("POST")
            .uri("/v1/node/add")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"id":"durability-probe","labels":[]}"#))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["error"]["category"], "durability");
        assert_eq!(body["error"]["code"], "GENESIS_DURABILITY_ERROR");
        assert_eq!(body["error"]["status"], 503);
        assert!(!body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .is_empty());
    }

    #[tokio::test]
    async fn typed_transaction_contract_returns_durability_envelope() {
        let directory = TempDir::new().unwrap();
        let storage = Storage::open(crate::OpenOptions {
            path: directory.path().to_string_lossy().into_owned(),
            page_cache_mb: Some(16),
            read_only: Some(false),
            vector_dim: Some(2),
            retention: None,
        })
        .unwrap();
        storage.recovery_required.store(true, Ordering::SeqCst);
        let app = build_router(AppState {
            storage: Arc::new(RwLock::new(storage)),
            api_key: None,
            query_admission: Arc::new(Semaphore::new(DEFAULT_QUERY_ADMISSION)),
        });

        let request = Request::builder()
            .method("POST")
            .uri("/v1/transaction/commit")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"transaction_id":"typed-durability","expected_frontier":null,"relational":[],"graph":{"nodes":[],"edges":[]},"vectors":[]}"#,
            ))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["contract_version"], API_ERROR_CONTRACT_V1);
        assert_eq!(body["error"]["category"], "durability");
        assert_eq!(body["error"]["code"], "GENESIS_DURABILITY_ERROR");
        assert_eq!(body["error"]["status"], 503);
        assert!(body["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .starts_with("RECOVERY_REQUIRED:"));
    }

    #[test]
    fn cors_layer_from_never_panics_on_bad_values() {
        for value in ["", "bad\nvalue", "\u{7f}", "http://ok.example"] {
            let _ = cors_layer_from(Some(value));
        }
        let _ = cors_layer_from(None);
        let _ = cors_layer_from(Some("*"));
    }

    #[test]
    fn validate_cors_origin_reports_bad_values() {
        assert!(validate_cors_origin("*").is_ok());
        assert!(validate_cors_origin("https://app.example").is_ok());
        assert!(validate_cors_origin("bad\nvalue").is_err());
    }

    #[tokio::test]
    async fn retired_edge_impact_is_a_validation_error() {
        let (_directory, app) = test_app();
        assert_kimpact_validation(
            app,
            "/v1/edge/add",
            r#"{"id":"legacy-impact","from":"a","to":"b","rel":"R","impact":0.7}"#,
        )
        .await;
    }

    #[tokio::test]
    async fn retired_hybrid_alpha_is_a_validation_error() {
        let (_directory, app) = test_app();
        assert_kimpact_validation(
            app,
            "/v1/search/hybrid",
            r#"{"query_vector":[1.0,0.0],"k":1,"alpha":0.0}"#,
        )
        .await;
    }

    #[tokio::test]
    async fn query_ir_legacy_alpha_and_hybrid_modes_are_validation_errors() {
        let (_directory, app) = test_app();
        let alpha = r#"{"contract_version":"query-ir.v1","request_id":"legacy-alpha","operation":{"kind":"search","mode":"vector","target_id":null,"query_vector":[1.0,0.0],"collection":null,"filters":null,"k":1,"alpha":0.0,"language":null,"ef_search":null,"oversample":null}}"#;
        let hybrid = r#"{"contract_version":"query-ir.v1","request_id":"legacy-hybrid","operation":{"kind":"search","mode":"hybrid","target_id":null,"query_vector":[1.0,0.0],"collection":null,"filters":null,"k":1,"alpha":null,"language":null,"ef_search":null,"oversample":null}}"#;
        assert_kimpact_validation(app.clone(), "/v1/query/ir", alpha).await;
        assert_kimpact_validation(app, "/v1/query/ir", hybrid).await;
    }
}
