use crate::common;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use common::{body_json, build};

fn json_request(method: &str, uri: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn get_request(uri: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}

fn with_bearer(mut req: Request<Body>, token: &str) -> Request<Body> {
    req.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    req
}

#[tokio::test]
async fn health_is_reachable_without_auth() {
    let app = build(Some("secret-token")).await;
    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/health"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["status"], "ok");
}

#[tokio::test]
async fn protected_route_without_token_is_rejected() {
    let app = build(Some("secret-token")).await;
    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/settings"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = body_json(resp).await;
    assert_eq!(body["error"]["code"], "unauthorized");
}

#[tokio::test]
async fn bearer_token_grants_access() {
    let app = build(Some("secret-token")).await;
    let resp = app
        .router
        .clone()
        .oneshot(with_bearer(get_request("/api/settings"), "secret-token"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn wrong_bearer_token_is_rejected() {
    let app = build(Some("secret-token")).await;
    let resp = app
        .router
        .clone()
        .oneshot(with_bearer(get_request("/api/settings"), "nope"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_with_wrong_token_is_rejected() {
    let app = build(Some("secret-token")).await;
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/auth/login",
            json!({ "token": "nope" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_sets_cookie_that_grants_access() {
    let app = build(Some("secret-token")).await;
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/auth/login",
            json!({ "token": "secret-token" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let set_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.starts_with("tekmeris_session="));
    assert!(set_cookie.contains("HttpOnly"));
    let cookie_pair = set_cookie.split(';').next().unwrap().to_string();

    let mut req = get_request("/api/settings");
    req.headers_mut()
        .insert(header::COOKIE, cookie_pair.parse().unwrap());
    let resp = app.router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn auth_status_is_reachable_without_auth() {
    let app = build(Some("secret-token")).await;
    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/auth/status"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["authenticated"], false);
    assert_eq!(body["auth_required"], true);
}

#[tokio::test]
async fn auth_disabled_when_no_token_configured() {
    let app = build(None).await;
    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/settings"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn settings_put_and_get_roundtrip() {
    let app = build(None).await;
    let resp = app
        .router
        .clone()
        .oneshot(json_request("PUT", "/api/settings/theme", json!("dark")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/settings"))
        .await
        .unwrap();
    let body = body_json(resp).await;
    assert_eq!(body["theme"], "dark");
}

#[tokio::test]
async fn provider_crud_never_leaks_api_key() {
    let app = build(None).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/providers",
            json!({
                "name": "LM Studio",
                "kind": "lmstudio",
                "base_url": "http://host:1234/v1",
                "api_key": "super-secret"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["has_api_key"], true);
    assert!(body.get("api_key").is_none());
    let id = body["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/providers/{id}")))
        .await
        .unwrap();
    let body = body_json(resp).await;
    assert!(body.get("api_key").is_none());
    assert_eq!(body["has_api_key"], true);

    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/providers"))
        .await
        .unwrap();
    let body = body_json(resp).await;
    assert!(body
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p.get("api_key").is_none()));
}

#[tokio::test]
async fn provider_create_rejects_unknown_kind() {
    let app = build(None).await;
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/providers",
            json!({ "name": "x", "kind": "bogus", "base_url": "http://x" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

async fn create_provider(app: &common::TestApp) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/providers",
            json!({ "name": "p", "kind": "openai_compat", "base_url": "http://x" }),
        ))
        .await
        .unwrap();
    let body = body_json(resp).await;
    body["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn model_crud_and_validation() {
    let app = build(None).await;
    let provider_id = create_provider(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/models",
            json!({ "provider_id": provider_id, "name": "qwen", "role": "bogus" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/models",
            json!({ "provider_id": provider_id, "name": "qwen", "role": "main", "context_len": 32768 }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    let model_id = body["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/models?provider_id={provider_id}"
        )))
        .await
        .unwrap();
    let body = body_json(resp).await;
    assert_eq!(body.as_array().unwrap().len(), 1);

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/models/{model_id}"),
            json!({ "name": "qwen2" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["name"], "qwen2");
}

#[tokio::test]
async fn deleting_provider_cascades_to_models() {
    let app = build(None).await;
    let provider_id = create_provider(&app).await;
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/models",
            json!({ "provider_id": provider_id, "name": "qwen", "role": "main" }),
        ))
        .await
        .unwrap();
    let body = body_json(resp).await;
    let model_id = body["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/providers/{provider_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/models/{model_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn project_create_defaults_mode_to_general_and_validates() {
    let app = build(None).await;
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/projects",
            json!({ "name": "p" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["mode"], "general");

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/projects",
            json!({ "name": "p", "mode": "bogus" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn chat_crud_rename_and_project_cascade_delete() {
    let app = build(None).await;
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/projects",
            json!({ "name": "p", "mode": "research" }),
        ))
        .await
        .unwrap();
    let body = body_json(resp).await;
    let project_id = body["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/chats"),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    let chat_id = body["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/chats/{chat_id}"),
            json!({ "title": "Renamed" }),
        ))
        .await
        .unwrap();
    let body = body_json(resp).await;
    assert_eq!(body["title"], "Renamed");

    let resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/projects/{project_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/chats/{chat_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}
