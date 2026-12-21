use crate::common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use serde_json::json;
use tower::ServiceExt;

use common::{body_json, body_text, build, FakeLatexEngine, TestApp};
use tekmeris_core::bibliography::build_bib_sources;
use tekmeris_core::db::sources as db_sources;
use tekmeris_core::docs::latex::LatexEngine;
use tekmeris_core::literature;
use tekmeris_core::llm::ChatResponse;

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

/// Same approach as `recipe_test.rs`: splits a collected
/// `text/event-stream` body into `(event_name, data_json)` pairs in the
/// order they appeared.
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

fn with_latex_engine(app: &TestApp, engine: Arc<dyn LatexEngine>) -> Router {
    let mut state = app.state.clone();
    state.latex = engine;
    tekmeris_core::api::router(state)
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

fn outline_response(sections: &[(&str, &str, Vec<&str>)]) -> ChatResponse {
    let sections_json: Vec<serde_json::Value> = sections
        .iter()
        .map(|(heading, summary, keys)| {
            json!({ "heading": heading, "summary": summary, "source_keys": keys })
        })
        .collect();
    ChatResponse {
        content: json!({ "title": "Mobilität der Zukunft", "sections": sections_json }).to_string(),
        ..Default::default()
    }
}

#[tokio::test]
async fn happy_path_sets_a_ready_latex_document_and_lists_it_on_the_message() {
    let app = build(None).await;
    let (_project_id, chat_id) = setup_project_with_model(&app).await;

    app.mock.push_response(outline_response(&[
        ("Einleitung", "Führt ins Thema ein.", vec![]),
        ("Hauptteil", "Vertieft den Stand der Forschung.", vec![]),
        ("Fazit", "Fasst die Ergebnisse zusammen.", vec![]),
    ]));

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/thesis_scaffold"),
            json!({ "topic": "Mobilität der Zukunft" }),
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
    let expected_steps = ["sources", "outline", "document"];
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
    assert_eq!(asset_event["kind"], "latex");

    let (_, done_payload) = events.last().unwrap();
    let message = &done_payload["message"];
    let content = message["content"].as_str().unwrap();
    assert!(content.contains("Einleitung"), "content was: {content}");
    assert!(content.contains("Hauptteil"), "content was: {content}");
    assert!(content.contains("Fazit"), "content was: {content}");
    assert!(
        content.contains("Das PDF liegt als Dokument"),
        "content was: {content}"
    );

    let assets = message["assets"].as_array().unwrap();
    assert_eq!(assets.len(), 1, "assets were: {assets:?}");
    assert_eq!(assets[0]["kind"], "latex");
    assert_eq!(assets[0]["status"], "ready");

    // The same linkage shows up when the message list is fetched fresh.
    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/chats/{chat_id}/messages")))
        .await
        .unwrap();
    let messages = body_json(resp).await;
    let messages = messages.as_array().unwrap();
    let assistant = messages
        .iter()
        .find(|m| m["role"] == "assistant")
        .expect("assistant message");
    let assets = assistant["assets"].as_array().unwrap();
    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0]["status"], "ready");
}

#[tokio::test]
async fn source_keys_the_model_invents_are_dropped_from_the_document() {
    let app = build(None).await;
    let (project_id, chat_id) = setup_project_with_model(&app).await;

    let record: literature::LitRecord = serde_json::from_value(json!({
        "title": "Grundlagen der Mobilitätsforschung",
        "authors": [{ "family": "Schmidt", "given": "Anna" }],
        "year": 2021,
        "doi": "10.1/mobilitaet",
        "kind": "article",
    }))
    .unwrap();
    literature::import_record(&app.state, &project_id, &record, false)
        .await
        .expect("import should succeed");

    let sources = db_sources::list_for_project(&app.state.pool, &project_id)
        .await
        .unwrap();
    let bib = build_bib_sources(&sources);
    let known_key = bib[0].citekey.clone();

    app.mock.push_response(outline_response(&[(
        "Einleitung",
        "Führt ins Thema ein.",
        vec![known_key.as_str(), "erfundener_schluessel"],
    )]));

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/thesis_scaffold"),
            json!({ "topic": "Mobilitätsforschung", "sections": 3 }),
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
    let asset_id = asset_event["asset_id"].as_str().unwrap();
    let version = asset_event["version"].as_i64().unwrap();

    // Poll the version until it leaves `rendering`.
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

    assert!(
        source.contains(&format!("\\textcite{{{known_key}}}")),
        "source was: {source}"
    );
    assert!(
        !source.contains("erfundener_schluessel"),
        "source was: {source}"
    );
}

#[tokio::test]
async fn a_failing_latex_engine_still_ends_in_done_with_the_failure_line() {
    let app = build(None).await;
    let (_project_id, chat_id) = setup_project_with_model(&app).await;
    let router = with_latex_engine(&app, Arc::new(FakeLatexEngine::failing("Zeile 3")));

    app.mock.push_response(outline_response(&[
        ("Einleitung", "Führt ein.", vec![]),
        ("Hauptteil", "Vertieft.", vec![]),
        ("Fazit", "Schließt ab.", vec![]),
    ]));

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/thesis_scaffold"),
            json!({ "topic": "Mobilität der Zukunft" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.last(), Some(&"done"));
    assert!(!names.contains(&"error"));

    let (_, done_payload) = events.last().unwrap();
    let content = done_payload["message"]["content"].as_str().unwrap();
    assert!(
        content.contains("Das Dokument konnte nicht gesetzt werden: LaTeX-Fehler: Zeile 3"),
        "content was: {content}"
    );

    let assets = done_payload["message"]["assets"].as_array().unwrap();
    assert_eq!(assets[0]["status"], "failed");
}

#[tokio::test]
async fn get_recipes_lists_all_recipes() {
    let app = build(None).await;
    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/recipes"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    let recipes = body.as_array().unwrap();
    assert_eq!(recipes.len(), 4, "recipes were: {recipes:?}");
    let ids: Vec<&str> = recipes.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&"literature_review"));
    assert!(ids.contains(&"thesis_scaffold"));
    assert!(ids.contains(&"slides_from_outline"));
    assert!(ids.contains(&"invoice_items_research"));

    let thesis = recipes
        .iter()
        .find(|r| r["id"] == "thesis_scaffold")
        .unwrap();
    assert_eq!(thesis["modes"], json!(["write"]));

    let slides = recipes
        .iter()
        .find(|r| r["id"] == "slides_from_outline")
        .unwrap();
    assert_eq!(slides["modes"], json!(["write", "learn"]));
}
