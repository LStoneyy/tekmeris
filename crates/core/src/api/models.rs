use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::models::{self, ModelPatch, ModelRecord};
use crate::db::providers;
use crate::error::{ApiError, ApiResult};
use crate::llm::probe::probe_model;
use crate::state::AppState;

const ALLOWED_ROLES: [&str; 2] = ["main", "fast"];

fn validate_role(role: &str) -> ApiResult<()> {
    if ALLOWED_ROLES.contains(&role) {
        Ok(())
    } else {
        Err(ApiError::UnprocessableEntity(format!(
            "invalid model role '{role}', expected one of {ALLOWED_ROLES:?}"
        )))
    }
}

#[derive(Debug, Serialize)]
pub struct ModelResponse {
    pub id: String,
    pub provider_id: String,
    pub name: String,
    pub role: String,
    pub context_len: Option<i64>,
    pub capabilities: Option<Value>,
    pub created_at: String,
}

impl From<ModelRecord> for ModelResponse {
    fn from(r: ModelRecord) -> Self {
        Self {
            id: r.id,
            provider_id: r.provider_id,
            name: r.name,
            role: r.role,
            context_len: r.context_len,
            capabilities: r.capabilities,
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ListModelsQuery {
    pub provider_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateModelRequest {
    pub provider_id: String,
    pub name: String,
    pub role: String,
    #[serde(default)]
    pub context_len: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
pub struct UpdateModelRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub context_len: Option<Option<i64>>,
}

pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<ListModelsQuery>,
) -> ApiResult<Json<Vec<ModelResponse>>> {
    let records = models::list(&state.pool, query.provider_id.as_deref()).await?;
    Ok(Json(records.into_iter().map(Into::into).collect()))
}

pub async fn create(
    State(state): State<AppState>,
    Json(body): Json<CreateModelRequest>,
) -> ApiResult<Json<ModelResponse>> {
    validate_role(&body.role)?;
    // Ensures the provider exists before accepting a dangling reference.
    providers::get(&state.pool, &body.provider_id).await?;
    let record = models::create(
        &state.pool,
        &body.provider_id,
        &body.name,
        &body.role,
        body.context_len,
    )
    .await?;
    Ok(Json(record.into()))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<ModelResponse>> {
    let record = models::get(&state.pool, &id).await?;
    Ok(Json(record.into()))
}

pub async fn patch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateModelRequest>,
) -> ApiResult<Json<ModelResponse>> {
    if let Some(role) = &body.role {
        validate_role(role)?;
    }
    let record = models::update(
        &state.pool,
        &id,
        ModelPatch {
            name: body.name,
            role: body.role,
            context_len: body.context_len,
        },
    )
    .await?;
    Ok(Json(record.into()))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<axum::http::StatusCode> {
    models::delete(&state.pool, &id).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

pub async fn probe(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let model = models::get(&state.pool, &id).await?;
    let provider_record = providers::get(&state.pool, &model.provider_id).await?;
    let provider = (state.provider_factory)(&provider_record);
    let context_len_hint = model.context_len.map(|v| v as u32);
    let caps = probe_model(provider.as_ref(), &model.name, context_len_hint).await;
    let caps_value = serde_json::to_value(&caps).unwrap();
    models::set_capabilities(&state.pool, &id, &caps_value).await?;
    Ok(Json(caps_value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_role() {
        assert!(validate_role("main").is_ok());
        assert!(validate_role("bogus").is_err());
    }
}
