use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::util::deserialize_some;
use crate::db::providers::{self, ProviderPatch, ProviderRecord};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

const ALLOWED_KINDS: [&str; 3] = ["ollama", "lmstudio", "openai_compat"];

fn validate_kind(kind: &str) -> ApiResult<()> {
    if ALLOWED_KINDS.contains(&kind) {
        Ok(())
    } else {
        Err(ApiError::UnprocessableEntity(format!(
            "invalid provider kind '{kind}', expected one of {ALLOWED_KINDS:?}"
        )))
    }
}

#[derive(Debug, Serialize)]
pub struct ProviderResponse {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub base_url: String,
    pub has_api_key: bool,
    pub capabilities: Option<Value>,
    pub created_at: String,
}

impl From<ProviderRecord> for ProviderResponse {
    fn from(r: ProviderRecord) -> Self {
        Self {
            has_api_key: r.api_key.is_some(),
            id: r.id,
            name: r.name,
            kind: r.kind,
            base_url: r.base_url,
            capabilities: r.capabilities,
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateProviderRequest {
    pub name: String,
    pub kind: String,
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct UpdateProviderRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub api_key: Option<Option<String>>,
}

pub async fn list(State(state): State<AppState>) -> ApiResult<Json<Vec<ProviderResponse>>> {
    let records = providers::list(&state.pool).await?;
    Ok(Json(records.into_iter().map(Into::into).collect()))
}

pub async fn create(
    State(state): State<AppState>,
    Json(body): Json<CreateProviderRequest>,
) -> ApiResult<Json<ProviderResponse>> {
    validate_kind(&body.kind)?;
    let record = providers::create(
        &state.pool,
        &body.name,
        &body.kind,
        &body.base_url,
        body.api_key.as_deref(),
    )
    .await?;
    Ok(Json(record.into()))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<ProviderResponse>> {
    let record = providers::get(&state.pool, &id).await?;
    Ok(Json(record.into()))
}

pub async fn patch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateProviderRequest>,
) -> ApiResult<Json<ProviderResponse>> {
    if let Some(kind) = &body.kind {
        validate_kind(kind)?;
    }
    let record = providers::update(
        &state.pool,
        &id,
        ProviderPatch {
            name: body.name,
            kind: body.kind,
            base_url: body.base_url,
            api_key: body.api_key,
        },
    )
    .await?;
    Ok(Json(record.into()))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<axum::http::StatusCode> {
    providers::delete(&state.pool, &id).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

pub async fn remote_models(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<Value>>> {
    let record = providers::get(&state.pool, &id).await?;
    let provider = (state.provider_factory)(&record);
    let models = provider
        .list_models()
        .await
        .map_err(|e| ApiError::BadRequest(format!("could not list remote models: {e}")))?;
    let out = models
        .into_iter()
        .map(|m| serde_json::json!({ "id": m.id, "context_len": m.context_len }))
        .collect();
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_kind() {
        assert!(validate_kind("ollama").is_ok());
        assert!(validate_kind("bogus").is_err());
    }
}
