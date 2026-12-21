use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// Error type returned by API handlers. Serialises to
/// `{"error": {"code": "...", "message": "..."}}` with the matching status.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Unauthorized(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("für diesen Chat läuft bereits ein Durchgang")]
    TurnInProgress,
    #[error("{0}")]
    UnprocessableEntity(String),
    /// An upstream service (here: the LLM provider) failed or returned
    /// something unusable. Kept distinct from `Internal` so API clients
    /// can tell "we broke" from "the model/provider broke".
    #[error("{0}")]
    BadGateway(String),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl ApiError {
    fn code_and_status(&self) -> (&'static str, StatusCode) {
        match self {
            ApiError::BadRequest(_) => ("bad_request", StatusCode::BAD_REQUEST),
            ApiError::Unauthorized(_) => ("unauthorized", StatusCode::UNAUTHORIZED),
            ApiError::NotFound(_) => ("not_found", StatusCode::NOT_FOUND),
            ApiError::Conflict(_) => ("conflict", StatusCode::CONFLICT),
            ApiError::TurnInProgress => ("turn_in_progress", StatusCode::CONFLICT),
            ApiError::UnprocessableEntity(_) => {
                ("unprocessable_entity", StatusCode::UNPROCESSABLE_ENTITY)
            }
            ApiError::BadGateway(_) => ("bad_gateway", StatusCode::BAD_GATEWAY),
            ApiError::Internal(_) => ("internal_error", StatusCode::INTERNAL_SERVER_ERROR),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (code, status) = self.code_and_status();
        let message = if matches!(self, ApiError::Internal(_)) {
            // The detailed cause stays in the log; callers never see
            // internals like DB errors or file paths in the response body.
            tracing::error!(error = %self, "internal error");
            "internal error".to_string()
        } else {
            self.to_string()
        };
        let body = Json(json!({
            "error": {
                "code": code,
                "message": message,
            }
        }));
        (status, body).into_response()
    }
}

impl From<crate::db::DbError> for ApiError {
    fn from(err: crate::db::DbError) -> Self {
        match err {
            crate::db::DbError::NotFound => ApiError::NotFound("resource not found".into()),
            crate::db::DbError::Sqlx(e) => ApiError::Internal(anyhow::anyhow!(e)),
        }
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn internal_error_body_hides_the_detailed_cause() {
        let err = ApiError::Internal(anyhow::anyhow!("db exploded: secret-token-xyz"));
        let resp = err.into_response();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["error"]["code"], "internal_error");
        assert_eq!(value["error"]["message"], "internal error");
        assert!(!bytes.windows(6).any(|w| w == b"secret"));
    }

    #[tokio::test]
    async fn non_internal_error_keeps_its_message() {
        let err = ApiError::NotFound("chat not found".into());
        let resp = err.into_response();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["error"]["code"], "not_found");
        assert_eq!(value["error"]["message"], "chat not found");
    }
}
