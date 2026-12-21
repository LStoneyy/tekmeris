use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use super::sources::{to_response, SourceResponse};
use crate::db::{projects, sources};
use crate::error::{ApiError, ApiResult};
use crate::legal::{
    self, default_index_cache_path, load_or_refresh_index, search_index, FetchLawError,
    ImportLawError, RefreshLawError, DEFAULT_MAX_AGE,
};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct ListLawsQuery {
    #[serde(default)]
    pub query: String,
}

#[derive(Debug, Serialize)]
pub struct LawIndexHit {
    pub slug: String,
    pub title: String,
}

fn map_fetch_error(err: FetchLawError) -> ApiError {
    match err {
        FetchLawError::InvalidSlug | FetchLawError::NotFound => {
            ApiError::NotFound("Dieses Gesetz wurde nicht gefunden.".into())
        }
        _ => ApiError::BadGateway("Die Gesetzesdatenbank ist nicht erreichbar.".into()),
    }
}

fn map_import_error(err: ImportLawError) -> ApiError {
    match err {
        ImportLawError::Db(e) => ApiError::from(e),
        ImportLawError::Json(e) => ApiError::Internal(anyhow::anyhow!(e)),
    }
}

fn map_refresh_error(err: RefreshLawError) -> ApiError {
    match err {
        RefreshLawError::NotALawSource => {
            ApiError::UnprocessableEntity("diese Quelle ist kein importiertes Gesetz".into())
        }
        RefreshLawError::Fetch(e) => map_fetch_error(e),
        RefreshLawError::Import(e) => map_import_error(e),
        RefreshLawError::Db(e) => ApiError::from(e),
    }
}

/// `GET /api/laws?query=...`
pub async fn list(
    State(state): State<AppState>,
    Query(params): Query<ListLawsQuery>,
) -> ApiResult<Json<Vec<LawIndexHit>>> {
    let cache_path = default_index_cache_path(&state.files_dir);
    let entries = load_or_refresh_index(state.laws.as_ref(), &cache_path, DEFAULT_MAX_AGE)
        .await
        .map_err(|_| ApiError::BadGateway("Die Gesetzesdatenbank ist nicht erreichbar.".into()))?;

    let query = params.query.trim();
    let hits: Vec<LawIndexHit> = if query.is_empty() {
        Vec::new()
    } else {
        search_index(&entries, query)
            .into_iter()
            .map(|e| LawIndexHit {
                slug: e.slug.clone(),
                title: e.title.clone(),
            })
            .collect()
    };
    Ok(Json(hits))
}

#[derive(Debug, Deserialize)]
pub struct AddLawRequest {
    pub slug: String,
}

/// `POST /api/projects/{id}/sources/law`
pub async fn create_law_source(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<AddLawRequest>,
) -> ApiResult<Json<SourceResponse>> {
    projects::get(&state.pool, &project_id).await?;

    let slug = body.slug.trim();
    if slug.is_empty() {
        return Err(ApiError::UnprocessableEntity(
            "slug must not be empty".into(),
        ));
    }

    let doc = state.laws.fetch(slug).await.map_err(map_fetch_error)?;
    let (record, _, _) = legal::import_law(&state, &project_id, &doc)
        .await
        .map_err(map_import_error)?;

    Ok(Json(to_response(&state.pool, record).await?))
}

/// `POST /api/sources/{id}/refresh-law`
pub async fn refresh_law(
    State(state): State<AppState>,
    Path(source_id): Path<String>,
) -> ApiResult<Json<SourceResponse>> {
    let source = sources::get(&state.pool, &source_id).await?;
    let updated = legal::refresh_one(&state, &source)
        .await
        .map_err(map_refresh_error)?;
    Ok(Json(to_response(&state.pool, updated).await?))
}
