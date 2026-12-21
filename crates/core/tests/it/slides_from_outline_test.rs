use crate::common;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use common::{body_json, body_text, build, TestApp};
use tekmeris_core::llm::{ChatResponse, LlmError};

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

fn multipart_request(uri: &str, filename: &str, bytes: &[u8]) -> Request<Body> {
    let boundary = "tekmeris-slides-test-boundary";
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

/// Same approach as `thesis_scaffold_test.rs`/`recipe_test.rs`: splits a
/// collected `text/event-stream` body into `(event_name, data_json)`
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

async fn setup_project_with_model(app: &TestApp) -> (String, String) {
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
            json!({ "name": "p", "mode": "write", "main_model_id": model_id }),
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

    (project_id, chat_id)
}

async fn wait_for_source_ready(app: &TestApp, source_id: &str) -> serde_json::Value {
    for _ in 0..200 {
        let resp = app
            .router
            .clone()
            .oneshot(get_request(&format!("/api/sources/{source_id}")))
            .await
            .unwrap();
        let body = body_json(resp).await;
        if body["status"] == "ready" || body["status"] == "failed" {
            return body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("source {source_id} never reached a terminal status");
}

/// Uploads a plain-text source mentioning `Mondfahrzeuge` (a word that
/// occurs nowhere else in the test suite's fixtures) and waits for it to
/// finish ingesting, so the `passages` step can retrieve a real chunk
/// for the recipe's own topic.
async fn upload_topic_source(app: &TestApp, project_id: &str) -> String {
    const MARKDOWN: &str = "# Mondfahrzeuge\n\nMondfahrzeuge mussten in den Mondstaub-Bedingungen \
                             zuverlässig fahren und wurden für die Apollo-Missionen eigens \
                             entwickelt.\n";
    let resp = app
        .router
        .clone()
        .oneshot(multipart_request(
            &format!("/api/projects/{project_id}/sources"),
            "mondfahrzeuge.md",
            MARKDOWN.as_bytes(),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let id = body_json(resp).await["id"].as_str().unwrap().to_string();
    let body = wait_for_source_ready(app, &id).await;
    assert_eq!(body["status"], "ready", "source should ingest cleanly");
    id
}

const TOPIC: &str = "Mondfahrzeuge in den Apollo-Missionen";

fn outline_response(slides: &[(&str, Vec<&str>)]) -> ChatResponse {
    let slides_json: Vec<serde_json::Value> = slides
        .iter()
        .map(|(title, refs)| {
            json!({
                "title": title,
                "bullets": ["Ein kurzer Stichpunkt."],
                "source_refs": refs,
                "notes": "Kurze Sprechernotiz.",
            })
        })
        .collect();
    ChatResponse {
        content: json!({
            "title": "Mondfahrzeuge",
            "subtitle": null,
            "slides": slides_json,
        })
        .to_string(),
        ..Default::default()
    }
}

fn empty_outline_response() -> ChatResponse {
    ChatResponse {
        content: json!({ "title": "Leer", "subtitle": null, "slides": [] }).to_string(),
        ..Default::default()
    }
}

#[tokio::test]
async fn pptx_happy_path_retrieves_passages_and_sets_a_ready_deck() {
    let app = build(None).await;
    let (project_id, chat_id) = setup_project_with_model(&app).await;
    upload_topic_source(&app, &project_id).await;

    app.mock.push_response(outline_response(&[
        ("Einleitung", vec!["S1"]),
        ("Technik", vec!["S1"]),
        ("Fazit", vec![]),
    ]));

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/slides_from_outline"),
            json!({ "topic": TOPIC, "format": "pptx", "slides": 3 }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.first(), Some(&"message_start"));
    assert_eq!(names.last(), Some(&"done"));
    assert!(names.contains(&"asset"));

    let step_events: Vec<(usize, String, String)> = events
        .iter()
        .filter(|(n, _)| n == "recipe_step")
        .map(|(_, p)| {
            (
                p["index"].as_u64().unwrap() as usize,
                p["step"].as_str().unwrap().to_string(),
                p["status"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let expected_steps = ["passages", "outline", "slides"];
    for (expected_index, expected_id) in expected_steps.iter().enumerate() {
        assert!(
            step_events.iter().any(|(i, s, status)| *i == expected_index
                && s == expected_id
                && status == "running"),
            "missing running event for {expected_id}"
        );
        assert!(
            step_events
                .iter()
                .any(|(i, s, status)| *i == expected_index && s == expected_id && status == "done"),
            "missing done event for {expected_id}"
        );
    }

    let asset_event = events
        .iter()
        .find(|(n, _)| n == "asset")
        .map(|(_, p)| p.clone())
        .expect("asset event");
    assert_eq!(asset_event["kind"], "pptx");
    let asset_id = asset_event["asset_id"].as_str().unwrap().to_string();
    let version = asset_event["version"].as_i64().unwrap();
    assert_eq!(version, 1);

    let (_, done_payload) = events.last().unwrap();
    let message = &done_payload["message"];
    let content = message["content"].as_str().unwrap();
    assert!(content.contains("1. Einleitung"), "content was: {content}");
    assert!(content.contains("[S1]"), "content was: {content}");

    let entries = message["citations"]["entries"].as_array().unwrap();
    assert!(
        entries.iter().any(|e| e["label"] == "S1"),
        "entries were: {entries:?}"
    );
    let used: Vec<&str> = message["citations"]["used"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(used.contains(&"S1"), "used was: {used:?}");

    let assets = message["assets"].as_array().unwrap();
    assert_eq!(assets.len(), 1, "assets were: {assets:?}");
    assert_eq!(assets[0]["kind"], "pptx");
    assert_eq!(assets[0]["status"], "ready");

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/assets/{asset_id}/versions/{version}/source"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let source = body_text(resp).await;
    let outline: serde_json::Value = serde_json::from_str(&source).expect("outline JSON");
    assert_eq!(outline["slides"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn beamer_format_sets_a_latex_deck_with_frames() {
    let app = build(None).await;
    let (project_id, chat_id) = setup_project_with_model(&app).await;
    upload_topic_source(&app, &project_id).await;

    app.mock.push_response(outline_response(&[
        ("Einleitung", vec!["S1"]),
        ("Technik", vec![]),
        ("Fazit", vec![]),
    ]));

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/slides_from_outline"),
            json!({ "topic": TOPIC, "format": "beamer", "slides": 3 }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let asset_event = events
        .iter()
        .find(|(n, _)| n == "asset")
        .map(|(_, p)| p.clone())
        .expect("asset event");
    assert_eq!(asset_event["kind"], "latex");
    let asset_id = asset_event["asset_id"].as_str().unwrap().to_string();
    let version = asset_event["version"].as_i64().unwrap();

    let mut source = String::new();
    for _ in 0..200 {
        let resp = app
            .router
            .clone()
            .oneshot(get_request(&format!(
                "/api/assets/{asset_id}/versions/{version}/source"
            )))
            .await
            .unwrap();
        if resp.status() == StatusCode::OK {
            source = body_text(resp).await;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(source.contains("\\begin{frame}"), "source was: {source}");

    let (_, done_payload) = events.last().unwrap();
    let assets = done_payload["message"]["assets"].as_array().unwrap();
    assert_eq!(assets[0]["kind"], "latex");
    assert_eq!(assets[0]["status"], "ready");
}

#[tokio::test]
async fn invented_source_refs_are_dropped_from_the_stored_outline() {
    let app = build(None).await;
    let (project_id, chat_id) = setup_project_with_model(&app).await;
    upload_topic_source(&app, &project_id).await;

    app.mock.push_response(outline_response(&[
        ("Einleitung", vec!["S1", "S99"]),
        ("Technik", vec![]),
        ("Fazit", vec![]),
    ]));

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/slides_from_outline"),
            json!({ "topic": TOPIC, "format": "pptx", "slides": 3 }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let asset_event = events
        .iter()
        .find(|(n, _)| n == "asset")
        .map(|(_, p)| p.clone())
        .expect("asset event");
    let asset_id = asset_event["asset_id"].as_str().unwrap().to_string();
    let version = asset_event["version"].as_i64().unwrap();

    let mut source = String::new();
    for _ in 0..200 {
        let resp = app
            .router
            .clone()
            .oneshot(get_request(&format!(
                "/api/assets/{asset_id}/versions/{version}/source"
            )))
            .await
            .unwrap();
        if resp.status() == StatusCode::OK {
            source = body_text(resp).await;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(!source.contains("S99"), "source was: {source}");

    let outline: serde_json::Value = serde_json::from_str(&source).expect("outline JSON");
    let first_slide_refs = outline["slides"][0]["source_refs"].as_array().unwrap();
    let refs: Vec<&str> = first_slide_refs
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect();
    assert_eq!(refs, vec!["S1"], "refs were: {refs:?}");
}

#[tokio::test]
async fn an_outline_invalid_twice_in_a_row_aborts_with_an_error_and_no_asset() {
    let app = build(None).await;
    let (_project_id, chat_id) = setup_project_with_model(&app).await;

    app.mock.push_response(empty_outline_response());
    app.mock.push_response(empty_outline_response());

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/slides_from_outline"),
            json!({ "topic": TOPIC }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.last(), Some(&"error"));
    assert!(!names.contains(&"done"));
    assert!(!names.contains(&"asset"));
}

#[tokio::test]
async fn a_transport_error_in_the_outline_step_aborts_with_model_unreachable() {
    let app = build(None).await;
    let (_project_id, chat_id) = setup_project_with_model(&app).await;

    app.mock.push_response_error(LlmError::Timeout);

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/slides_from_outline"),
            json!({ "topic": TOPIC }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.last(), Some(&"error"));
    assert!(!names.contains(&"done"));

    let (_, error_payload) = events.last().unwrap();
    let message = error_payload["message"].as_str().unwrap();
    assert!(
        message.starts_with("Das Modell ist nicht erreichbar."),
        "message was: {message}"
    );
}
