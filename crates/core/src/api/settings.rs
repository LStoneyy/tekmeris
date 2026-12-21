use axum::extract::{Path, State};
use axum::Json;
use serde_json::Value;

use crate::db::settings;
use crate::error::ApiResult;
use crate::state::AppState;

/// Keys ending in `_api_key` or `.api_key` carry a secret (e.g.
/// `search.brave_api_key`, `embedding.api_key`):
/// their value is never sent back to the client, only whether one is
/// set, via this placeholder.
const SECRET_PLACEHOLDER: &str = "***";

fn is_secret_key(key: &str) -> bool {
    key.ends_with("_api_key") || key.ends_with(".api_key")
}

pub async fn get_all(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let mut all = settings::get_all(&state.pool).await?;
    for (key, value) in all.iter_mut() {
        if is_secret_key(key) && !value.is_null() {
            *value = Value::String(SECRET_PLACEHOLDER.to_string());
        }
    }
    Ok(Json(serde_json::to_value(all).unwrap()))
}

pub async fn put(
    State(state): State<AppState>,
    Path(key): Path<String>,
    Json(value): Json<Value>,
) -> ApiResult<Json<Value>> {
    // The client only ever sees the masked placeholder for a secret key,
    // so if it sends that straight back (e.g. a settings form that
    // round-trips the value it was shown) this must not overwrite the
    // real stored key with the literal placeholder.
    if is_secret_key(&key) && value.as_str() == Some(SECRET_PLACEHOLDER) {
        return Ok(Json(value));
    }
    settings::set(&state.pool, &key, &value).await?;
    // A changed `embedding.*` setting (mode, base URL, model, API key)
    // can mean a different model/dimension is now active: sync the
    // vector table for it in the background rather than block this
    // response on a probe/reindex that may take a while (or fail if the
    // new endpoint isn't reachable yet).
    if key.starts_with("embedding.") {
        let state = state.clone();
        tokio::spawn(async move {
            crate::retrieval::sync_vector_index(&state).await;
        });
    }
    Ok(Json(value))
}

#[derive(serde::Serialize)]
pub struct SearchTestResponse {
    pub ok: bool,
    pub provider: Option<&'static str>,
    pub result_count: usize,
    pub error: Option<String>,
}

/// `POST /api/settings/search/test`: runs a fixed query against whatever
/// backend `search.*` currently configures, so the settings UI can show
/// whether it actually works without the caller picking a real query.
pub async fn test_search(State(state): State<AppState>) -> ApiResult<Json<SearchTestResponse>> {
    let provider = match &state.search_override {
        Some(p) => Ok(p.clone()),
        None => crate::web::resolve_search_provider(&state.pool, state.http_client.clone())
            .await
            .map_err(|e| e.to_string()),
    };

    let provider = match provider {
        Ok(p) => p,
        Err(err) => {
            return Ok(Json(SearchTestResponse {
                ok: false,
                provider: None,
                result_count: 0,
                error: Some(err),
            }))
        }
    };

    match provider.search("test", 3).await {
        Ok(results) => Ok(Json(SearchTestResponse {
            ok: true,
            provider: Some(provider.name()),
            result_count: results.len(),
            error: None,
        })),
        Err(err) => Ok(Json(SearchTestResponse {
            ok: false,
            provider: Some(provider.name()),
            result_count: 0,
            error: Some(err.to_string()),
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::is_secret_key;

    #[test]
    fn api_keys_count_as_secrets_in_both_spellings() {
        assert!(is_secret_key("search.brave_api_key"));
        assert!(is_secret_key("zotero.web_api_key"));
        assert!(is_secret_key("embedding.api_key"));
        assert!(!is_secret_key("embedding.model"));
        assert!(!is_secret_key("embedding.base_url"));
    }
}
