use crate::common;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use tower::ServiceExt;

use common::build_with_cors;

const ALLOWED_ORIGIN: &str = "tauri://localhost";
const OTHER_ORIGIN: &str = "https://evil.example";

fn preflight(origin: &str) -> Request<Body> {
    Request::builder()
        .method("OPTIONS")
        .uri("/api/health")
        .header(header::ORIGIN, origin)
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
        .body(Body::empty())
        .unwrap()
}

fn get_with_origin(uri: &str, origin: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .header(header::ORIGIN, origin)
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn preflight_from_allowed_origin_gets_cors_header() {
    let app = build_with_cors(None, &[ALLOWED_ORIGIN]).await;

    let resp = app
        .router
        .clone()
        .oneshot(preflight(ALLOWED_ORIGIN))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some(ALLOWED_ORIGIN)
    );
}

#[tokio::test]
async fn preflight_from_disallowed_origin_has_no_cors_header() {
    let app = build_with_cors(None, &[ALLOWED_ORIGIN]).await;

    let resp = app
        .router
        .clone()
        .oneshot(preflight(OTHER_ORIGIN))
        .await
        .unwrap();

    assert!(resp
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());
}

#[tokio::test]
async fn empty_cors_origins_means_no_cors_headers_at_all() {
    let app = build_with_cors(None, &[]).await;

    let resp = app
        .router
        .clone()
        .oneshot(get_with_origin("/api/health", ALLOWED_ORIGIN))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());
}

#[tokio::test]
async fn authenticated_request_from_allowed_origin_carries_cors_header() {
    let app = build_with_cors(Some("secret-token"), &[ALLOWED_ORIGIN]).await;

    let mut req = get_with_origin("/api/settings", ALLOWED_ORIGIN);
    req.headers_mut().insert(
        header::AUTHORIZATION,
        "Bearer secret-token".parse().unwrap(),
    );

    let resp = app.router.clone().oneshot(req).await.unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some(ALLOWED_ORIGIN)
    );
}
