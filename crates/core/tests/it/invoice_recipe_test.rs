use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use crate::common::{self, body_json, body_text, FakeLawProvider};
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

/// Same approach as `slides_from_outline_test.rs`: splits a collected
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

/// A `TestApp` whose `laws` provider is the fixture-backed fake (serving
/// both `ustg_1980` and a synthetic `ustdv_1980`) instead of the real
/// `gesetze-im-internet.de` client.
async fn app_with_fake_laws() -> (common::TestApp, Arc<FakeLawProvider>) {
    let mut app = common::build(None).await;
    let provider = Arc::new(FakeLawProvider::fixture());
    app.state.laws = provider.clone();
    app.router = tekmeris_core::api::router(app.state.clone());
    (app, provider)
}

async fn setup_project_with_model(app: &common::TestApp) -> (String, String) {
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
            json!({ "name": "p", "mode": "invoice", "main_model_id": model_id }),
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

fn request_body() -> serde_json::Value {
    json!({
        "service": "Steuerberatung für ein Einzelunternehmen",
        "supply_kind": "service",
        "customer": "inland_business",
        "tax_status": "kleinunternehmer",
    })
}

fn analysis_response(refs_for_position: &[&str], refs_for_detail: &[&str]) -> ChatResponse {
    ChatResponse {
        content: json!({
            "positions": [{
                "label": "Beratung",
                "description": "Steuerberatung als Dienstleistung",
                "tax_treatment": "steuerfrei nach § 19 UStG",
                "refs": refs_for_position,
            }],
            "mandatory_details": [{
                "label": "Hinweis auf Kleinunternehmerregelung",
                "explanation": "Die Rechnung muss auf § 19 UStG hinweisen",
                "refs": refs_for_detail,
            }],
            "notes": [],
        })
        .to_string(),
        ..Default::default()
    }
}

fn unreferenced_response() -> ChatResponse {
    ChatResponse {
        content: json!({
            "positions": [{
                "label": "Beratung",
                "description": "Steuerberatung als Dienstleistung",
                "tax_treatment": "steuerfrei",
                "refs": ["S999"],
            }],
            "mandatory_details": [{
                "label": "Unbelegt",
                "explanation": "Ohne gültigen Beleg",
                "refs": ["S999"],
            }],
            "notes": [],
        })
        .to_string(),
        ..Default::default()
    }
}

#[tokio::test]
async fn happy_path_kleinunternehmer_inland_business_runs_every_step_and_cites_the_norms() {
    let (app, _provider) = app_with_fake_laws().await;
    let (_project_id, chat_id) = setup_project_with_model(&app).await;

    app.mock.push_response(analysis_response(&["S1"], &["S1"]));

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/invoice_items_research"),
            request_body(),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.first(), Some(&"message_start"));
    assert_eq!(names.last(), Some(&"done"));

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
    let expected_steps = ["laws", "norms", "web", "analysis"];
    for (expected_index, expected_id) in expected_steps.iter().enumerate() {
        assert!(
            step_events
                .iter()
                .any(|(i, s, _)| *i == expected_index && s == expected_id),
            "missing event for step {expected_id}"
        );
    }
    assert!(step_events
        .iter()
        .any(|(i, s, status)| *i == 0 && s == "laws" && status == "done"));
    assert!(step_events
        .iter()
        .any(|(i, s, status)| *i == 1 && s == "norms" && status == "done"));
    assert!(step_events
        .iter()
        .any(|(i, s, status)| *i == 2 && s == "web" && status == "skipped"));
    assert!(step_events
        .iter()
        .any(|(i, s, status)| *i == 3 && s == "analysis" && status == "done"));

    // The model must have been shown § 19 Abs. 1 and § 14 Abs. 4 among
    // the passages for this case.
    let requests = app.mock.received_chat_requests();
    assert_eq!(requests.len(), 1);
    let prompt = &requests[0].messages.last().unwrap().content;
    assert!(prompt.contains("§ 19 Abs. 1"), "prompt was: {prompt}");
    assert!(prompt.contains("§ 14 Abs. 4"), "prompt was: {prompt}");

    let (_, done_payload) = events.last().unwrap();
    let message = &done_payload["message"];
    let content = message["content"].as_str().unwrap();
    assert!(
        content.contains("## Zulässige Positionen"),
        "content was: {content}"
    );
    assert!(
        content.contains("## Pflichtangaben"),
        "content was: {content}"
    );
    assert!(
        content.ends_with("Hinweis: Dies ist keine Rechts- oder Steuerberatung."),
        "content was: {content}"
    );

    let entries = message["citations"]["entries"].as_array().unwrap();
    assert!(
        entries.iter().any(|e| e["label"] == "S1"),
        "entries were: {entries:?}"
    );

    // A chat that starts with a recipe is named after the request.
    let chat = tekmeris_core::db::chats::get(&app.state.pool, &chat_id)
        .await
        .unwrap();
    assert!(
        chat.title.as_deref().is_some_and(|t| !t.trim().is_empty()),
        "title was: {:?}",
        chat.title
    );
}

#[tokio::test]
async fn a_model_that_never_grounds_its_answer_in_a_passage_fails_the_recipe() {
    let (app, _provider) = app_with_fake_laws().await;
    let (_project_id, chat_id) = setup_project_with_model(&app).await;

    app.mock.push_response(unreferenced_response());
    app.mock.push_response(unreferenced_response());

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/invoice_items_research"),
            request_body(),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let (name, payload) = events.last().unwrap();
    assert_eq!(name, "error");
    assert!(
        payload["message"]
            .as_str()
            .unwrap()
            .contains("Pflichtangaben"),
        "payload was: {payload:?}"
    );

    // Exactly the first attempt plus the one explicit retry, no more.
    assert_eq!(app.mock.received_chat_requests().len(), 2);
}

#[tokio::test]
async fn an_unreachable_law_database_without_an_already_imported_law_fails_in_german() {
    let (app, provider) = app_with_fake_laws().await;
    provider.set_failing(true);
    let (_project_id, chat_id) = setup_project_with_model(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/invoice_items_research"),
            request_body(),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let (name, payload) = events.last().unwrap();
    assert_eq!(name, "error");
    assert_eq!(
        payload["message"].as_str().unwrap(),
        "Die Gesetzesdatenbank ist nicht erreichbar."
    );

    // The model is never even asked when the laws can't be provided.
    assert_eq!(app.mock.received_chat_requests().len(), 0);
}

#[tokio::test]
async fn a_model_that_is_unreachable_surfaces_the_shared_german_message() {
    let (app, _provider) = app_with_fake_laws().await;
    let (_project_id, chat_id) = setup_project_with_model(&app).await;

    app.mock
        .push_response_error(LlmError::Other("boom".to_string()));

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/invoice_items_research"),
            request_body(),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let (name, payload) = events.last().unwrap();
    assert_eq!(name, "error");
    assert!(
        payload["message"]
            .as_str()
            .unwrap()
            .contains("Das Modell ist nicht erreichbar."),
        "payload was: {payload:?}"
    );
}

#[tokio::test]
async fn get_recipes_lists_all_four_recipes_including_invoice_items_research() {
    let app = common::build(None).await;
    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/recipes"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let recipes = body_json(resp).await;
    let recipes = recipes.as_array().unwrap();
    assert_eq!(recipes.len(), 4);
    let ids: Vec<&str> = recipes.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&"invoice_items_research"));
}
