use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use super::sources::{to_response, SourceResponse};
use crate::db::projects;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::web::search::{SearchError, SearchResult, DEFAULT_LIMIT, MAX_LIMIT};
use crate::web::service::SaveWebSourceError;
use crate::web::{save_web_source, FetchError};

#[derive(Debug, Deserialize)]
pub struct WebSearchRequest {
    pub query: String,
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct WebSearchResponse {
    pub provider: &'static str,
    pub results: Vec<SearchResult>,
}

fn map_search_error(err: SearchError) -> ApiError {
    match err {
        SearchError::NotConfigured => ApiError::Conflict(format!("search_not_configured: {err}")),
        other => ApiError::UnprocessableEntity(other.to_string()),
    }
}

/// `POST /api/projects/{id}/web-search`
pub async fn web_search(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<WebSearchRequest>,
) -> ApiResult<Json<WebSearchResponse>> {
    projects::get(&state.pool, &project_id).await?;

    if body.query.trim().is_empty() {
        return Err(ApiError::UnprocessableEntity(
            "query must not be empty".into(),
        ));
    }
    let limit = body.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);

    let provider = match &state.search_override {
        Some(p) => p.clone(),
        None => crate::web::resolve_search_provider(&state.pool, state.http_client.clone())
            .await
            .map_err(map_search_error)?,
    };

    let results = provider
        .search(&body.query, limit)
        .await
        .map_err(map_search_error)?;

    Ok(Json(WebSearchResponse {
        provider: provider.name(),
        results,
    }))
}

#[derive(Debug, Deserialize)]
pub struct CreateWebSourceRequest {
    pub url: String,
}

fn map_save_error(err: SaveWebSourceError) -> ApiError {
    match err {
        SaveWebSourceError::Fetch(fetch_err) => match fetch_err {
            FetchError::InvalidScheme
            | FetchError::Blocked
            | FetchError::TooManyRedirects
            | FetchError::TooLarge
            | FetchError::Timeout
            | FetchError::DnsFailure
            | FetchError::HttpStatus(_)
            | FetchError::UnsupportedContentType(_)
            | FetchError::NoContent => ApiError::UnprocessableEntity(fetch_err.to_string()),
            FetchError::Network(e) => ApiError::UnprocessableEntity(format!("Netzwerkfehler: {e}")),
            FetchError::IsPdf { .. } => {
                ApiError::Internal(anyhow::anyhow!("unexpected IsPdf after PDF handling"))
            }
        },
        SaveWebSourceError::Db(e) => ApiError::from(e),
        SaveWebSourceError::Io(e) => ApiError::Internal(anyhow::anyhow!(e)),
    }
}

/// `POST /api/projects/{id}/sources/web`
pub async fn create_web_source(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<CreateWebSourceRequest>,
) -> ApiResult<Json<SourceResponse>> {
    projects::get(&state.pool, &project_id).await?;

    if body.url.trim().is_empty() {
        return Err(ApiError::UnprocessableEntity(
            "url must not be empty".into(),
        ));
    }

    let record = save_web_source(&state, &project_id, &body.url)
        .await
        .map_err(map_save_error)?;

    Ok(Json(to_response(&state.pool, record).await?))
}
