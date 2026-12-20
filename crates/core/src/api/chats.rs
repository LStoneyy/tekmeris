use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::chats::{self, ChatRecord};
use crate::db::projects;
use crate::error::ApiResult;
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct ChatResponse {
    pub id: String,
    pub project_id: String,
    pub title: Option<String>,
    pub source_filter: Option<Value>,
    pub created_at: String,
    pub summary: Option<String>,
}

impl From<ChatRecord> for ChatResponse {
    fn from(r: ChatRecord) -> Self {
        Self {
            id: r.id,
            project_id: r.project_id,
            title: r.title,
            source_filter: r.source_filter,
            created_at: r.created_at,
            summary: r.summary,
        }
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct CreateChatRequest {
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateChatRequest {
    pub title: String,
}

pub async fn list_for_project(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> ApiResult<Json<Vec<ChatResponse>>> {
    projects::get(&state.pool, &project_id).await?;
    let records = chats::list_for_project(&state.pool, &project_id).await?;
    Ok(Json(records.into_iter().map(Into::into).collect()))
}

pub async fn create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<CreateChatRequest>,
) -> ApiResult<Json<ChatResponse>> {
    projects::get(&state.pool, &project_id).await?;
    let record = chats::create(&state.pool, &project_id, body.title.as_deref()).await?;
    Ok(Json(record.into()))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<ChatResponse>> {
    let record = chats::get(&state.pool, &id).await?;
    Ok(Json(record.into()))
}

pub async fn patch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateChatRequest>,
) -> ApiResult<Json<ChatResponse>> {
    let record = chats::set_title(&state.pool, &id, &body.title).await?;
    Ok(Json(record.into()))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<axum::http::StatusCode> {
    chats::delete(&state.pool, &id).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
