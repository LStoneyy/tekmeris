use crate::common;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use common::{body_json, body_text, build, TestApp};
use tekmeris_core::db::chats;
use tekmeris_core::db::messages as message_db;
use tekmeris_core::llm::{ChatResponse, StreamEvent};

fn json_request(method: &str, uri: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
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

/// Builds a project + chat on a model with a small `context_len`, so a
/// handful of long messages are enough to overflow the verbatim history
/// budget. Also turns off the citation-check pass, which otherwise makes
/// its own non-streaming calls that would pollute `received_chat_requests`.
async fn setup_small_context_chat(app: &TestApp, context_len: i64) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "PUT",
            "/api/settings/verification.enabled",
            json!(false),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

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
            json!({ "provider_id": provider_id, "name": "qwen", "role": "main", "context_len": context_len }),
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
    body_json(resp).await["id"].as_str().unwrap().to_string()
}

fn turn_script() -> Vec<Result<StreamEvent, tekmeris_core::llm::LlmError>> {
    vec![
        Ok(StreamEvent::ContentDelta("Alles klar.".into())),
        Ok(StreamEvent::Done {
            finish_reason: Some("stop".into()),
            usage: None,
        }),
    ]
}

async fn post_message(app: &TestApp, chat_id: &str, content: &str) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/messages"),
            json!({ "content": content }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_text(resp).await
}

// Comfortably under the ~716-token (2048 * 35%) history budget on its own.
const SMALL_TURN_CHARS: usize = 100;
// On its own, together with a small recent turn, pushes the total over
// budget, so it has to be the one that falls out.
const HUGE_TURN_CHARS: usize = 3000;

async fn insert_turn(
    pool: &sqlx::SqlitePool,
    chat_id: &str,
    user_text: &str,
    assistant_text: &str,
) -> String {
    message_db::create(pool, chat_id, "user", user_text, None, None, None, None)
        .await
        .unwrap();
    let assistant = message_db::create(
        pool,
        chat_id,
        "assistant",
        assistant_text,
        None,
        None,
        None,
        None,
    )
    .await
    .unwrap();
    assistant.id
}

#[tokio::test]
async fn long_chat_triggers_exactly_one_summary_call_and_stores_it() {
    let app = build(None).await;
    let chat_id = setup_small_context_chat(&app, 2048).await;
    let pool = app.state.pool.clone();

    insert_turn(
        &pool,
        &chat_id,
        &"ALT ".repeat(HUGE_TURN_CHARS / 4),
        &"ALT-ANTWORT ".repeat(HUGE_TURN_CHARS / 12),
    )
    .await;
    insert_turn(&pool, &chat_id, "kurze frage eins", "kurze antwort eins").await;

    app.mock.push_response(ChatResponse {
        content: "Zusammenfassung: es ging um alte Themen.".into(),
        ..Default::default()
    });
    app.mock.push_stream(turn_script());

    let text = post_message(&app, &chat_id, "und jetzt?").await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();

    let summarizing_pos = names.iter().position(|n| *n == "summarizing");
    let delta_pos = names.iter().position(|n| *n == "delta");
    assert!(
        summarizing_pos.is_some(),
        "expected a summarizing event, got {names:?}"
    );
    assert!(summarizing_pos.unwrap() < delta_pos.unwrap());

    assert_eq!(app.mock.received_chat_requests().len(), 1);

    let chat = chats::get(&pool, &chat_id).await.unwrap();
    assert_eq!(
        chat.summary.as_deref(),
        Some("Zusammenfassung: es ging um alte Themen.")
    );
    assert!(chat.summary_until.is_some());
}

#[tokio::test]
async fn next_turn_reuses_the_stored_summary_without_another_summary_call() {
    let app = build(None).await;
    let chat_id = setup_small_context_chat(&app, 2048).await;
    let pool = app.state.pool.clone();

    let old_assistant_id = insert_turn(
        &pool,
        &chat_id,
        &"ALTERTEXT_MARKER ".repeat(HUGE_TURN_CHARS / 18),
        &"ALTERTEXT_MARKER_ANTWORT ".repeat(HUGE_TURN_CHARS / 25),
    )
    .await;
    insert_turn(&pool, &chat_id, "kurze frage", "kurze antwort").await;

    chats::set_summary(
        &pool,
        &chat_id,
        "Vorherige Zusammenfassung: wichtige Fakten X.",
        &old_assistant_id,
    )
    .await
    .unwrap();

    app.mock.push_stream(turn_script());
    post_message(&app, &chat_id, "weiter gehts").await;

    assert_eq!(
        app.mock.received_chat_requests().len(),
        0,
        "no summary call should have been made"
    );

    let requests = app.mock.received_stream_requests();
    let request = requests.last().unwrap();
    let contents: Vec<&str> = request
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect();

    assert!(
        contents.iter().any(
            |c| c.contains("Bisheriger Gesprächsverlauf (Zusammenfassung):")
                && c.contains("Vorherige Zusammenfassung: wichtige Fakten X.")
        ),
        "expected the summary system message, got {contents:?}"
    );
    assert!(
        !contents.iter().any(|c| c.contains("ALTERTEXT_MARKER")),
        "the summarised-away messages' text should not be resent, got {contents:?}"
    );
    assert!(contents.iter().any(|c| c.contains("kurze frage")));
}

#[tokio::test]
async fn summary_call_failing_still_completes_the_turn() {
    let app = build(None).await;
    let chat_id = setup_small_context_chat(&app, 2048).await;
    let pool = app.state.pool.clone();

    insert_turn(
        &pool,
        &chat_id,
        &"ALT ".repeat(HUGE_TURN_CHARS / 4),
        &"ALT-ANTWORT ".repeat(HUGE_TURN_CHARS / 12),
    )
    .await;
    insert_turn(&pool, &chat_id, "kurze frage", "kurze antwort").await;

    app.mock
        .push_response_error(tekmeris_core::llm::LlmError::Timeout);
    app.mock.push_stream(turn_script());

    let text = post_message(&app, &chat_id, "und jetzt?").await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.last(), Some(&"done"));

    let chat = chats::get(&pool, &chat_id).await.unwrap();
    assert_eq!(chat.summary, None);
}

#[tokio::test]
async fn short_chat_makes_no_summary_call_and_sends_the_full_history() {
    let app = build(None).await;
    let chat_id = setup_small_context_chat(&app, 2048).await;
    let pool = app.state.pool.clone();

    insert_turn(
        &pool,
        &chat_id,
        &"x".repeat(SMALL_TURN_CHARS),
        &"y".repeat(SMALL_TURN_CHARS),
    )
    .await;

    app.mock.push_stream(turn_script());
    post_message(&app, &chat_id, "hallo nochmal").await;

    assert_eq!(app.mock.received_chat_requests().len(), 0);
    let requests = app.mock.received_stream_requests();
    let request = requests.last().unwrap();
    let joined: String = request
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains(&"x".repeat(SMALL_TURN_CHARS)));
}
