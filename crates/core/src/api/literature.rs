use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::sources::{to_response, SourceResponse};
use crate::db::projects;
use crate::db::sources as db_sources;
use crate::error::{ApiError, ApiResult};
use crate::literature::{self, normalize_doi, ImportError, LitRecord, ProviderError};
use crate::state::AppState;

const DEFAULT_LIMIT: usize = 8;
const MAX_LIMIT: usize = 20;

#[derive(Debug, Deserialize)]
pub struct LiteratureSearchRequest {
    pub query: String,
    pub limit: Option<usize>,
    pub providers: Option<Vec<String>>,
    pub project_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LiteratureHit {
    #[serde(flatten)]
    pub record: LitRecord,
    pub in_project: bool,
    pub source_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LiteratureSearchResponse {
    pub records: Vec<LiteratureHit>,
    pub provider_errors: Vec<ProviderError>,
}

/// `POST /api/literature/search`
pub async fn search(
    State(state): State<AppState>,
    Json(body): Json<LiteratureSearchRequest>,
) -> ApiResult<Json<LiteratureSearchResponse>> {
    if body.query.trim().is_empty() {
        return Err(ApiError::UnprocessableEntity(
            "query must not be empty".into(),
        ));
    }
    let limit = body.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);

    if let Some(project_id) = &body.project_id {
        projects::get(&state.pool, project_id).await?;
    }

    let result = literature::search(&state, &body.query, limit, body.providers.as_deref()).await;

    let mut records = Vec::with_capacity(result.records.len());
    for record in result.records {
        let doi = record
            .doi
            .as_deref()
            .map(normalize_doi)
            .filter(|d| !d.is_empty());
        let (in_project, source_id) = match (&body.project_id, &doi) {
            (Some(project_id), Some(doi)) => {
                match db_sources::find_source_by_doi(&state.pool, project_id, doi).await? {
                    Some(source) => (true, Some(source.id)),
                    None => (false, None),
                }
            }
            _ => (false, None),
        };
        records.push(LiteratureHit {
            record,
            in_project,
            source_id,
        });
    }

    Ok(Json(LiteratureSearchResponse {
        records,
        provider_errors: result.provider_errors,
    }))
}

#[derive(Debug, Deserialize)]
pub struct ImportLiteratureRequest {
    pub record: LitRecord,
    #[serde(default)]
    pub fetch_pdf: bool,
}

fn map_import_error(err: ImportError) -> ApiError {
    match &err {
        ImportError::NotPdf | ImportError::Fetch(_) => {
            ApiError::UnprocessableEntity(err.to_string())
        }
        _ => ApiError::Internal(anyhow::anyhow!(err)),
    }
}

/// `POST /api/projects/{id}/literature/import`
pub async fn import(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<ImportLiteratureRequest>,
) -> ApiResult<(StatusCode, Json<SourceResponse>)> {
    projects::get(&state.pool, &project_id).await?;
    if body.record.title.trim().is_empty() {
        return Err(ApiError::UnprocessableEntity(
            "record.title must not be empty".into(),
        ));
    }

    let doi = body
        .record
        .doi
        .as_deref()
        .map(normalize_doi)
        .filter(|d| !d.is_empty());
    let already_existing = match &doi {
        Some(doi) => db_sources::find_source_by_doi(&state.pool, &project_id, doi)
            .await?
            .is_some(),
        None => false,
    };

    let source = literature::import_record(&state, &project_id, &body.record, body.fetch_pdf)
        .await
        .map_err(map_import_error)?;

    let status = if already_existing {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    let response = to_response(&state.pool, source).await?;
    Ok((status, Json(response)))
}
