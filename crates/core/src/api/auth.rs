use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::error::ApiError;
use crate::state::AppState;

pub const SESSION_COOKIE: &str = "tekmeris_session";
const COOKIE_CONTEXT: &str = "tekmeris-session-v1";

/// Derives the opaque session cookie value from the raw token. The raw
/// token itself is never stored in the cookie.
pub fn derive_session_value(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hasher.update(COOKIE_CONTEXT.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            if k == name {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    raw.strip_prefix("Bearer ").map(|s| s.to_string())
}

pub fn is_authenticated(expected_token: &str, headers: &HeaderMap) -> bool {
    if let Some(bearer) = bearer_token(headers) {
        if constant_time_eq(&bearer, expected_token) {
            return true;
        }
    }
    if let Some(cookie) = cookie_value(headers, SESSION_COOKIE) {
        let expected_cookie = derive_session_value(expected_token);
        if constant_time_eq(&cookie, &expected_cookie) {
            return true;
        }
    }
    false
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub token: String,
}

pub async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    let Some(expected) = &state.token else {
        return Err(ApiError::BadRequest("authentication is disabled".into()));
    };
    if !constant_time_eq(&body.token, expected) {
        return Err(ApiError::Unauthorized("invalid token".into()));
    }
    let cookie_value = derive_session_value(expected);
    let cookie = format!("{SESSION_COOKIE}={cookie_value}; HttpOnly; SameSite=Strict; Path=/");
    Ok((
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({ "ok": true })),
    )
        .into_response())
}

pub async fn logout() -> Response {
    let cookie = format!("{SESSION_COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({ "ok": true })),
    )
        .into_response()
}

pub async fn status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let auth_required = state.token.is_some();
    let authenticated = match &state.token {
        None => true,
        Some(token) => is_authenticated(token, &headers),
    };
    Json(json!({
        "authenticated": authenticated,
        "auth_required": auth_required,
    }))
    .into_response()
}

pub async fn require_auth(
    State(state): State<AppState>,
    req: Request<Body>,
    next: Next,
) -> Response {
    match &state.token {
        None => next.run(req).await,
        Some(token) => {
            if is_authenticated(token, req.headers()) {
                next.run(req).await
            } else {
                ApiError::Unauthorized("authentication required".into()).into_response()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_cookie_never_contains_raw_token() {
        let derived = derive_session_value("super-secret");
        assert_ne!(derived, "super-secret");
        assert_eq!(derived.len(), 64); // hex-encoded sha256
    }

    #[test]
    fn same_token_derives_to_same_cookie_value() {
        assert_eq!(derive_session_value("abc"), derive_session_value("abc"));
        assert_ne!(derive_session_value("abc"), derive_session_value("xyz"));
    }

    #[test]
    fn constant_time_eq_matches_equal_strings() {
        assert!(constant_time_eq("same", "same"));
        assert!(!constant_time_eq("same", "diff"));
        assert!(!constant_time_eq("a", "ab"));
    }
}
