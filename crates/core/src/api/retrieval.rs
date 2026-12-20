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
}

#[derive(Debug, Serialize)]
pub struct RerankerStatus {
    pub id: String,
}

#[derive(Debug, Serialize)]
pub struct RetrievalStatusResponse {
    pub embedder: Option<EmbedderStatus>,
    pub reranker: Option<RerankerStatus>,
    pub indexed_chunks: i64,
    pub total_chunks: i64,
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

    Ok(Json(RetrievalStatusResponse {
        embedder: state.embedder.as_ref().map(|e| EmbedderStatus {
            id: e.id(),
            dim: e.dim(),
        }),
        reranker: state
            .reranker
            .as_ref()
            .map(|r| RerankerStatus { id: r.id() }),
        indexed_chunks,
        total_chunks,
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
