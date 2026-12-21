use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use super::sources::{to_response, SourceResponse};
use crate::db::projects;
use crate::db::sources as db_sources;
use crate::error::{ApiError, ApiResult};
use crate::literature::types::normalize_doi;
use crate::state::AppState;
use crate::zotero::{self, ZoteroItem};

const DEFAULT_LIMIT: usize = 8;
const MAX_LIMIT: usize = 20;

#[derive(Debug, Serialize)]
pub struct ZoteroStatusResponse {
    pub mode: String,
    pub reachable: bool,
    pub better_bibtex: bool,
    pub message: Option<String>,
}

/// `GET /api/zotero/status`
pub async fn status(State(state): State<AppState>) -> ApiResult<Json<ZoteroStatusResponse>> {
    let settings = zotero::load_settings(&state.pool).await;
    let mode = match settings.mode {
        zotero::ZoteroMode::None => "none",
        zotero::ZoteroMode::Local => "local",
        zotero::ZoteroMode::Web => "web",
    };

    let Some(client) = zotero::client_from_settings(&state).await else {
        return Ok(Json(ZoteroStatusResponse {
            mode: mode.to_string(),
            reachable: false,
            better_bibtex: false,
            message: Some("Zotero ist nicht konfiguriert.".to_string()),
        }));
    };

    match client.status().await {
        Ok(s) => Ok(Json(ZoteroStatusResponse {
            mode: mode.to_string(),
            reachable: s.reachable,
            better_bibtex: s.better_bibtex,
            message: s.message,
        })),
        Err(err) => Ok(Json(ZoteroStatusResponse {
            mode: mode.to_string(),
            reachable: false,
            better_bibtex: false,
            message: Some(err.to_string()),
        })),
    }
}

#[derive(Debug, Deserialize)]
pub struct ZoteroSearchQuery {
    pub q: String,
    pub limit: Option<usize>,
    pub project_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ZoteroHit {
    #[serde(flatten)]
    pub item: ZoteroItem,
    pub in_project: bool,
    pub source_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ZoteroSearchResponse {
    pub items: Vec<ZoteroHit>,
}

fn not_configured() -> ApiError {
    ApiError::Conflict("zotero_not_configured: Zotero ist nicht konfiguriert.".to_string())
}

/// `GET /api/zotero/search?q=...&limit=...&project_id=...`
pub async fn search(
    State(state): State<AppState>,
    Query(query): Query<ZoteroSearchQuery>,
) -> ApiResult<Json<ZoteroSearchResponse>> {
    if query.q.trim().is_empty() {
        return Err(ApiError::UnprocessableEntity("q must not be empty".into()));
    }
    let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);

    if let Some(project_id) = &query.project_id {
        projects::get(&state.pool, project_id).await?;
    }

    let client = zotero::client_from_settings(&state)
        .await
        .ok_or_else(not_configured)?;
    let items = client
        .search(&query.q, limit)
        .await
        .map_err(|e| ApiError::UnprocessableEntity(e.to_string()))?;

    let mut hits = Vec::with_capacity(items.len());
    for item in items {
        let (in_project, source_id) = match &query.project_id {
            Some(project_id) => {
                match db_sources::find_source_by_zotero_key(&state.pool, project_id, &item.key)
                    .await?
                {
                    Some(source) => (true, Some(source.id)),
                    None => match item
                        .doi
                        .as_deref()
                        .map(normalize_doi)
                        .filter(|d| !d.is_empty())
                    {
                        Some(doi) => {
                            match db_sources::find_source_by_doi(&state.pool, project_id, &doi)
                                .await?
                            {
                                Some(source) => (true, Some(source.id)),
                                None => (false, None),
                            }
                        }
                        None => (false, None),
                    },
                }
            }
            None => (false, None),
        };
        hits.push(ZoteroHit {
            item,
            in_project,
            source_id,
        });
    }

    Ok(Json(ZoteroSearchResponse { items: hits }))
}

#[derive(Debug, Deserialize)]
pub struct ZoteroImportRequest {
    pub keys: Vec<String>,
    #[serde(default)]
    pub with_pdf: bool,
}

#[derive(Debug, Serialize)]
pub struct ZoteroImportResult {
    pub key: String,
    pub source: Option<SourceResponse>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ZoteroImportResponse {
    pub results: Vec<ZoteroImportResult>,
}

/// `POST /api/projects/{id}/zotero/import`
pub async fn import(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<ZoteroImportRequest>,
) -> ApiResult<Json<ZoteroImportResponse>> {
    projects::get(&state.pool, &project_id).await?;
    if body.keys.is_empty() {
        return Err(ApiError::UnprocessableEntity(
            "keys must not be empty".into(),
        ));
    }

    let client = zotero::client_from_settings(&state)
        .await
        .ok_or_else(not_configured)?;
    let outcomes = zotero::import_items(
        &state,
        client.as_ref(),
        &project_id,
        &body.keys,
        body.with_pdf,
    )
    .await;

    let mut results = Vec::with_capacity(outcomes.len());
    for outcome in outcomes {
        let source = match outcome.source {
            Some(record) => Some(to_response(&state.pool, record).await?),
            None => None,
        };
        results.push(ZoteroImportResult {
            key: outcome.key,
            source,
            error: outcome.error,
        });
    }

    Ok(Json(ZoteroImportResponse { results }))
}
