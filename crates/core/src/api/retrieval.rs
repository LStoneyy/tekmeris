use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::projects;
use crate::error::{ApiError, ApiResult};
use crate::retrieval::{hybrid_search, SearchHit, SearchParams};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct SearchRequest {
    pub query: String,
    pub limit: Option<usize>,
    pub source_ids: Option<Vec<String>>,
    pub rerank: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct SearchResponse {
    pub hits: Vec<SearchHit>,
}

/// `POST /projects/{id}/search`
pub async fn search(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<SearchRequest>,
) -> ApiResult<Json<SearchResponse>> {
    projects::get(&state.pool, &project_id).await?;

    if body.query.trim().is_empty() {
        return Err(ApiError::UnprocessableEntity(
            "query must not be empty".into(),
        ));
    }

    let mut params = SearchParams::new(project_id, body.query);
    if let Some(limit) = body.limit {
        params.limit = limit;
    }
    params.source_ids = body.source_ids;
    params.use_reranker = body.rerank.unwrap_or(true);

    let hits = hybrid_search(
        &state.pool,
        state.embedder.as_deref(),
        state.reranker.as_deref(),
        params,
    )
    .await
    .map_err(ApiError::Internal)?;

    Ok(Json(SearchResponse { hits }))
}

#[derive(Debug, Serialize)]
pub struct EmbedderStatus {
    pub id: String,
    pub dim: usize,
    pub ready: bool,
}

#[derive(Debug, Serialize)]
pub struct RerankerStatus {
    pub id: String,
    pub ready: bool,
}

#[derive(Debug, Serialize)]
pub struct RetrievalStatusResponse {
    pub embedder: Option<EmbedderStatus>,
    pub reranker: Option<RerankerStatus>,
    pub indexed_chunks: i64,
    pub total_chunks: i64,
    /// Whether a configured embedder or reranker is still loading (e.g.
    /// downloading weights on first use), so the UI can show that search
    /// is temporarily running FTS-only / without reranking instead of
    /// looking like it found nothing.
    pub loading: bool,
    /// How embedding is configured: `off`, `remote` (an OpenAI-compatible
    /// `/embeddings` endpoint), or `local` (bundled ONNX models).
    pub mode: String,
    /// Whether `mode` has enough settings to actually be attempted (a
    /// model and a reachable base URL, or the local-models equivalent).
    /// Settings-only, never implies the service has actually answered
    /// yet - see `embedder.ready` for that.
    pub configured: bool,
}

/// `GET /retrieval/status`
pub async fn status(State(state): State<AppState>) -> ApiResult<Json<RetrievalStatusResponse>> {
    let indexed_chunks = crate::retrieval::vector::vector_count(&state.pool)
        .await
        .map_err(ApiError::Internal)?;
    let total_chunks: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chunks")
        .fetch_one(&state.pool)
        .await
        .map_err(|e| ApiError::Internal(anyhow::anyhow!(e)))?;

    // Settings-only, no network call: see `remote::mode_and_configured`.
    let (mode, configured) = crate::retrieval::remote::mode_and_configured(&state.pool)
        .await
        .map_err(ApiError::Internal)?;

    // Only count the embedder as "loading" when it is actually configured:
    // an unconfigured `RemoteEmbedder` is permanently `!is_ready()` (it has
    // nothing to probe), which must read as "not loading, just unused" -
    // not as an endless loading state. The reranker has no such
    // perpetually-unconfigured placeholder (it only exists once local
    // models are actually set up), so its readiness is used as-is.
    let embedder_loading = configured && state.embedder.as_ref().is_some_and(|e| !e.is_ready());
    let reranker_loading = state.reranker.as_ref().is_some_and(|r| !r.is_ready());

    Ok(Json(RetrievalStatusResponse {
        embedder: state.embedder.as_ref().map(|e| EmbedderStatus {
            id: e.id(),
            dim: e.dim(),
            ready: e.is_ready(),
        }),
        reranker: state.reranker.as_ref().map(|r| RerankerStatus {
            id: r.id(),
            ready: r.is_ready(),
        }),
        indexed_chunks,
        total_chunks,
        loading: embedder_loading || reranker_loading,
        mode,
        configured,
    }))
}

/// `POST /retrieval/reindex`: re-embeds every `ready` source in the
/// background and answers immediately.
pub async fn reindex(State(state): State<AppState>) -> ApiResult<(StatusCode, Json<Value>)> {
    let indexer = state.indexer.clone();
    let pool = state.pool.clone();
    tokio::spawn(async move {
        if let Err(err) = crate::retrieval::reindex_all_ready_sources(&pool, indexer.as_ref()).await
        {
            tracing::error!(error = %err, "manual reindex failed");
        }
    });
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({ "status": "started" })),
    ))
}
