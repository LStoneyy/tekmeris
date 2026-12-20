mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

use common::{body_json, body_text, build};
use tekmeris_core::db::messages as message_db;
use tekmeris_core::llm::{LlmError, StreamEvent, Usage};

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

/// Splits a collected `text/event-stream` body into `(event_name, data_json)`
/// pairs in the order they appeared.
fn parse_sse(text: &str) -> Vec<(String, serde_json::Value)> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        if block.trim().is_empty() {
            continue;
        }
        let mut event = None;
        let mut data = None;
        for line in block.lines() {
            if let Some(v) = line.strip_prefix("event:") {
                event = Some(v.trim().to_string());
            } else if let Some(v) = line.strip_prefix("data:") {
                data = Some(v.trim().to_string());
            }
        }
        if let (Some(event), Some(data)) = (event, data) {
            out.push((event, serde_json::from_str(&data).unwrap()));
        }
    }
    out
}

async fn setup_project_with_model(app: &common::TestApp) -> (String, String, String) {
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
    let provider_id = body_json(resp).await["id"].as_str().unwrap().to_string();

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
    let model_id = body_json(resp).await["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/projects",
            json!({ "name": "p", "mode": "general", "main_model_id": model_id }),
        ))
        .await
        .unwrap();
    let project_id = body_json(resp).await["id"].as_str().unwrap().to_string();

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
    let chat_id = body_json(resp).await["id"].as_str().unwrap().to_string();

    (project_id, model_id, chat_id)
}

#[tokio::test]
async fn full_chat_sse_flow_persists_messages_and_sets_title() {
    let app = build(None).await;
    let (_project_id, _model_id, chat_id) = setup_project_with_model(&app).await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ReasoningDelta("denke nach...".into())),
        Ok(StreamEvent::ContentDelta("Hallo".into())),
        Ok(StreamEvent::ContentDelta(" Welt".into())),
        Ok(StreamEvent::Done {
            finish_reason: Some("stop".into()),
            usage: Some(Usage {
                prompt_tokens: Some(5),
                completion_tokens: Some(2),
            }),
        }),
    ]);

    let long_content = "Hi, wie geht es dir heute und was gibt es Neues auf der ganzen weiten Welt";
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/messages"),
            json!({ "content": long_content }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/event-stream"
    );

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        vec!["message_start", "reasoning", "delta", "delta", "done"]
    );

    let (_, start_payload) = &events[0];
    assert_eq!(start_payload["user_message"]["content"], long_content);
    assert!(start_payload["assistant_message_id"].as_str().is_some());

    let (_, done_payload) = events.last().unwrap();
    assert_eq!(done_payload["message"]["content"], "Hallo Welt");
    assert_eq!(done_payload["message"]["reasoning"], "denke nach...");
    assert_eq!(done_payload["message"]["role"], "assistant");

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/chats/{chat_id}/messages")))
        .await
        .unwrap();
    let messages = body_json(resp).await;
    let messages = messages.as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["content"], "Hallo Welt");

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/chats/{chat_id}")))
        .await
        .unwrap();
    let chat = body_json(resp).await;
    let title = chat["title"].as_str().unwrap();
    assert!(!title.is_empty());
    assert!(title.chars().count() <= 60);
    assert!(long_content.starts_with(title));
}

#[tokio::test]
async fn missing_model_configuration_errors_before_stream_starts() {
    let app = build(None).await;
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/projects",
            json!({ "name": "p", "mode": "general" }),
        ))
        .await
        .unwrap();
    let project_id = body_json(resp).await["id"].as_str().unwrap().to_string();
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
    let chat_id = body_json(resp).await["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/messages"),
            json!({ "content": "hi" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/json"
    );
    let body = body_json(resp).await;
    assert_eq!(body["error"]["code"], "unprocessable_entity");
}

#[tokio::test]
async fn unknown_chat_returns_404_before_stream_starts() {
    let app = build(None).await;
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/chats/does-not-exist/messages",
            json!({ "content": "hi" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn provider_error_mid_stream_persists_partial_message_and_emits_error() {
    let app = build(None).await;
    let (_project_id, _model_id, chat_id) = setup_project_with_model(&app).await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta("partial answer".into())),
        Err(LlmError::Other("connection dropped".into())),
    ]);

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/messages"),
            json!({ "content": "hi" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, vec!["message_start", "delta", "error"]);

    let (_, error_payload) = events.last().unwrap();
    assert!(error_payload["code"].as_str().is_some());
    assert!(error_payload["message"].as_str().is_some());

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/chats/{chat_id}/messages")))
        .await
        .unwrap();
    let messages = body_json(resp).await;
    let messages = messages.as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["content"], "partial answer");
}

/// Reads exactly one chunk of a streaming body, then drops the rest: a
/// stand-in for a client that closes the connection partway through.
async fn read_one_frame_then_drop(resp: axum::response::Response) {
    let mut body = resp.into_body();
    let _ = body.frame().await;
    // `body` (and whatever it holds, like the response's mpsc receiver)
    // is dropped here.
}

#[tokio::test]
async fn client_disconnect_does_not_lose_the_assistant_answer() {
    let app = build(None).await;
    let (_project_id, _model_id, chat_id) = setup_project_with_model(&app).await;

    // Spread the scripted events out so the request is still in flight
    // when we drop the response after its first chunk.
    app.mock.push_stream_delayed(
        vec![
            Ok(StreamEvent::ContentDelta("Hallo".into())),
            Ok(StreamEvent::ContentDelta(" Welt".into())),
            Ok(StreamEvent::ContentDelta(", wie geht's?".into())),
            Ok(StreamEvent::Done {
                finish_reason: Some("stop".into()),
                usage: None,
            }),
        ],
        Some(Duration::from_millis(40)),
    );

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/messages"),
            json!({ "content": "hi" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    read_one_frame_then_drop(resp).await;

    // The provider is still being consumed by the detached task even
    // though nothing reads the SSE body anymore; poll until it persists.
    let expected = "Hallo Welt, wie geht's?";
    let mut assistant_content = None;
    for _ in 0..50 {
        let records = message_db::list_for_chat(&app.state.pool, &chat_id)
            .await
            .unwrap();
        if let Some(m) = records.iter().find(|m| m.role == "assistant") {
            assistant_content = Some(m.content.clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert_eq!(assistant_content.as_deref(), Some(expected));
}
