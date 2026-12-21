use crate::common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

use common::{body_json, body_text, build};
use tekmeris_core::db::messages as message_db;
use tekmeris_core::llm::{ChatResponse, LlmError, StreamEvent, Usage};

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

fn multipart_request(uri: &str, filename: &str, bytes: &[u8]) -> Request<Body> {
    let boundary = "tekmeris-sse-test-boundary";
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    Request::builder()
        .method("POST")
        .uri(uri)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap()
}

async fn upload_markdown(app: &common::TestApp, project_id: &str, markdown: &str) {
    let resp = app
        .router
        .clone()
        .oneshot(multipart_request(
            &format!("/api/projects/{project_id}/sources"),
            "mietrecht.md",
            markdown.as_bytes(),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let id = body_json(resp).await["id"].as_str().unwrap().to_string();
    for _ in 0..200 {
        let resp = app
            .router
            .clone()
            .oneshot(get_request(&format!("/api/sources/{id}")))
            .await
            .unwrap();
        let body = body_json(resp).await;
        if body["status"] == "ready" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("source never reached ready");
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
        vec![
            "message_start",
            "reasoning",
            "delta",
            "delta",
            "citations",
            "done"
        ]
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

/// A panic inside the turn (here: the provider itself panics) must not
/// leave the SSE stream hanging without a terminal event, and must not
/// leave the chat stuck as "running" either.
#[tokio::test]
async fn panic_in_turn_emits_an_error_event_and_clears_the_running_turn() {
    let app = build(None).await;
    let (_project_id, _model_id, chat_id) = setup_project_with_model(&app).await;

    app.mock.push_panic_stream();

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
    assert_eq!(names, vec!["message_start", "error"]);

    let (_, error_payload) = events.last().unwrap();
    assert!(error_payload["code"].as_str().is_some());
    assert!(error_payload["message"].as_str().is_some());

    // The running-turn guard must have been cleared, so a follow-up
    // message can be sent right away instead of hitting 409.
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/messages"),
            json!({ "content": "noch einmal" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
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

#[tokio::test]
async fn tool_call_persists_tool_calls_citations_and_a_tool_runs_row() {
    let app = build(None).await;
    let (_project_id, _model_id, chat_id) = setup_project_with_model(&app).await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ToolCallDelta {
            index: 0,
            id: Some("call-1".into()),
            name: Some("search_sources".into()),
            arguments_delta: r#"{"query": "Miete"}"#.into(),
        }),
        Ok(StreamEvent::Done {
            finish_reason: Some("tool_calls".into()),
            usage: None,
        }),
    ]);
    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta("Antwort.".into())),
        Ok(StreamEvent::Done {
            finish_reason: Some("stop".into()),
            usage: None,
        }),
    ]);

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/messages"),
            json!({ "content": "Was gilt zur Miete?" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains(&"tool_start"));
    assert!(names.contains(&"tool_result"));
    assert!(names.contains(&"citations"));
    let done_pos = names.iter().position(|n| *n == "done").unwrap();
    let tool_start_pos = names.iter().position(|n| *n == "tool_start").unwrap();
    let tool_result_pos = names.iter().position(|n| *n == "tool_result").unwrap();
    let citations_pos = names.iter().position(|n| *n == "citations").unwrap();
    assert!(tool_start_pos < tool_result_pos);
    assert!(tool_result_pos < done_pos);
    assert!(citations_pos < done_pos);

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/chats/{chat_id}/messages")))
        .await
        .unwrap();
    let messages = body_json(resp).await;
    let messages = messages.as_array().unwrap();
    let assistant = messages.iter().find(|m| m["role"] == "assistant").unwrap();
    let tool_calls = assistant["tool_calls"].as_array().unwrap();
    assert_eq!(tool_calls.len(), 1);
    assert_eq!(tool_calls[0]["tool"], "search_sources");
    assert!(assistant["citations"]["entries"].is_array());
    let assistant_id = assistant["id"].as_str().unwrap();

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/messages/{assistant_id}/tool-runs"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let runs = body_json(resp).await;
    let runs = runs.as_array().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["tool"], "search_sources");
}

#[tokio::test]
async fn cancel_stops_a_slow_stream_and_persists_partial_message() {
    let app = build(None).await;
    let (_project_id, _model_id, chat_id) = setup_project_with_model(&app).await;

    app.mock.push_stream_delayed(
        vec![
            Ok(StreamEvent::ContentDelta("Teil ".into())),
            Ok(StreamEvent::ContentDelta("Antwort".into())),
            Ok(StreamEvent::ContentDelta(" mehr".into())),
            Ok(StreamEvent::Done {
                finish_reason: Some("stop".into()),
                usage: None,
            }),
        ],
        Some(Duration::from_millis(60)),
    );

    let router = app.router.clone();
    let chat_id_for_task = chat_id.clone();
    let request_task = tokio::spawn(async move {
        router
            .oneshot(json_request(
                "POST",
                &format!("/api/chats/{chat_id_for_task}/messages"),
                json!({ "content": "hi" }),
            ))
            .await
            .unwrap()
    });

    // Give the request time to start, the turn to register itself in
    // `running_turns`, and the first scripted delta (at ~60ms) to go out
    // before we cancel, so there is partial text to persist.
    tokio::time::sleep(Duration::from_millis(110)).await;

    let cancel_resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/chats/{chat_id}/cancel"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cancel_resp.status(), StatusCode::NO_CONTENT);

    let resp = request_task.await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains(&"done"));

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
    let content = assistant_content.expect("partial assistant message should be persisted");
    assert!(!content.is_empty());
    assert!("Teil Antwort mehr".starts_with(&content));
}

#[tokio::test]
async fn second_message_while_a_turn_is_running_returns_409() {
    let app = build(None).await;
    let (_project_id, _model_id, chat_id) = setup_project_with_model(&app).await;

    app.mock.push_stream_delayed(
        vec![
            Ok(StreamEvent::ContentDelta("...".into())),
            Ok(StreamEvent::Done {
                finish_reason: Some("stop".into()),
                usage: None,
            }),
        ],
        Some(Duration::from_millis(150)),
    );

    let router = app.router.clone();
    let chat_id_for_task = chat_id.clone();
    let request_task = tokio::spawn(async move {
        router
            .oneshot(json_request(
                "POST",
                &format!("/api/chats/{chat_id_for_task}/messages"),
                json!({ "content": "hi" }),
            ))
            .await
            .unwrap()
    });

    tokio::time::sleep(Duration::from_millis(60)).await;

    let second = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/messages"),
            json!({ "content": "hi again" }),
        ))
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::CONFLICT);
    let body = body_json(second).await;
    assert_eq!(body["error"]["code"], "turn_in_progress");

    let _ = request_task.await.unwrap();
}

#[tokio::test]
async fn cancel_on_a_chat_without_a_running_turn_returns_404() {
    let app = build(None).await;
    let (_project_id, _model_id, chat_id) = setup_project_with_model(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/chats/{chat_id}/cancel"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

const MIETRECHT_MD: &str = "# Mietrecht\n\nDer Vermieter muss die Mietsache in einem vertragsgemaessen Zustand ueberlassen. Kuendigungsfristen im Mietrecht sind gesetzlich geregelt und schuetzen den Mieter vor kurzfristigem Verlust der Wohnung.\n";

#[tokio::test]
async fn cited_answer_emits_verifying_and_verification_before_done_and_persists_the_report() {
    let app = build(None).await;
    let (project_id, _model_id, chat_id) = setup_project_with_model(&app).await;
    upload_markdown(&app, &project_id, MIETRECHT_MD).await;

    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(
            "Der Vermieter muss die Mietsache ordentlich uebergeben [S1].".into(),
        )),
        Ok(StreamEvent::Done {
            finish_reason: Some("stop".into()),
            usage: None,
        }),
    ]);
    app.mock.push_response(ChatResponse {
        content: r#"{"results":[{"n":1,"verdict":"supported","reason":"steht so im Ausschnitt"}]}"#
            .into(),
        ..Default::default()
    });

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/messages"),
            json!({ "content": "Was muss der Vermieter beachten?" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();

    let citations_pos = names.iter().position(|n| *n == "citations").unwrap();
    let verifying_pos = names
        .iter()
        .position(|n| *n == "verifying")
        .expect("expected a verifying event");
    let verification_pos = names
        .iter()
        .position(|n| *n == "verification")
        .expect("expected a verification event");
    let done_pos = names.iter().position(|n| *n == "done").unwrap();
    assert!(citations_pos < verifying_pos);
    assert!(verifying_pos < verification_pos);
    assert!(verification_pos < done_pos);

    let (_, verification_payload) = &events[verification_pos];
    assert!(verification_payload["report"]["sentences"].is_array());

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/chats/{chat_id}/messages")))
        .await
        .unwrap();
    let messages = body_json(resp).await;
    let messages = messages.as_array().unwrap();
    let assistant = messages.iter().find(|m| m["role"] == "assistant").unwrap();
    let sentences = assistant["citations"]["verification"]["sentences"]
        .as_array()
        .expect("expected a stored verification report");
    assert!(sentences.iter().any(|s| {
        s["verdict"] == "supported" && s["labels"].as_array().unwrap().contains(&json!("S1"))
    }));
}
