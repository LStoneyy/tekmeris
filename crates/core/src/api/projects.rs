use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use super::util::deserialize_some;
use crate::db::projects::{self, ProjectPatch, ProjectRecord};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

const ALLOWED_MODES: [&str; 6] = ["research", "learn", "write", "invoice", "legal", "general"];
const DEFAULT_MODE: &str = "general";

fn validate_mode(mode: &str) -> ApiResult<()> {
    if ALLOWED_MODES.contains(&mode) {
        Ok(())
    } else {
        Err(ApiError::UnprocessableEntity(format!(
            "invalid project mode '{mode}', expected one of {ALLOWED_MODES:?}"
        )))
    }
}

#[derive(Debug, Serialize)]
pub struct ProjectResponse {
    pub id: String,
    pub name: String,
    pub mode: String,
    pub citation_style: Option<String>,
    pub main_model_id: Option<String>,
    pub fast_model_id: Option<String>,
    pub created_at: String,
}

impl From<ProjectRecord> for ProjectResponse {
    fn from(r: ProjectRecord) -> Self {
        Self {
            id: r.id,
            name: r.name,
            mode: r.mode,
            citation_style: r.citation_style,
            main_model_id: r.main_model_id,
            fast_model_id: r.fast_model_id,
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateProjectRequest {
    pub name: String,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub citation_style: Option<String>,
    #[serde(default)]
    pub main_model_id: Option<String>,
    #[serde(default)]
    pub fast_model_id: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct UpdateProjectRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub citation_style: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub main_model_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub fast_model_id: Option<Option<String>>,
}

pub async fn list(State(state): State<AppState>) -> ApiResult<Json<Vec<ProjectResponse>>> {
    let records = projects::list(&state.pool).await?;
    Ok(Json(records.into_iter().map(Into::into).collect()))
}

pub async fn create(
    State(state): State<AppState>,
    Json(body): Json<CreateProjectRequest>,
) -> ApiResult<Json<ProjectResponse>> {
    let mode = body.mode.unwrap_or_else(|| DEFAULT_MODE.to_string());
    validate_mode(&mode)?;
    let record = projects::create(
        &state.pool,
        &body.name,
        &mode,
        body.citation_style.as_deref(),
        body.main_model_id.as_deref(),
        body.fast_model_id.as_deref(),
    )
    .await?;
    Ok(Json(record.into()))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<ProjectResponse>> {
    let record = projects::get(&state.pool, &id).await?;
    Ok(Json(record.into()))
}

pub async fn patch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateProjectRequest>,
) -> ApiResult<Json<ProjectResponse>> {
    if let Some(mode) = &body.mode {
        validate_mode(mode)?;
    }
    let record = projects::update(
        &state.pool,
        &id,
        ProjectPatch {
            name: body.name,
            mode: body.mode,
            citation_style: body.citation_style,
            main_model_id: body.main_model_id,
            fast_model_id: body.fast_model_id,
        },
    )
    .await?;
    Ok(Json(record.into()))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<axum::http::StatusCode> {
    projects::delete(&state.pool, &id).await?;
    let project_files_dir = state.files_dir.join(&id);
    if let Err(err) = tokio::fs::remove_dir_all(&project_files_dir).await {
        if err.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(error = %err, path = %project_files_dir.display(), "failed to remove project files directory");
        }
    }
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_mode() {
        assert!(validate_mode("general").is_ok());
        assert!(validate_mode("bogus").is_err());
    }
}
