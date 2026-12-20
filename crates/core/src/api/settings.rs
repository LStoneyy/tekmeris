use axum::extract::{Path, State};
use axum::Json;
use serde_json::Value;

use crate::db::settings;
use crate::error::ApiResult;
use crate::state::AppState;

pub async fn get_all(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let all = settings::get_all(&state.pool).await?;
    Ok(Json(serde_json::to_value(all).unwrap()))
}

pub async fn put(
    State(state): State<AppState>,
    Path(key): Path<String>,
    Json(value): Json<Value>,
) -> ApiResult<Json<Value>> {
    settings::set(&state.pool, &key, &value).await?;
    Ok(Json(value))
}
