use crate::common;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use common::{body_json, build, TestApp};
use tekmeris_core::db::sources as db_sources;
use tekmeris_core::harness::citations::CitationRegistry;
use tekmeris_core::llm::ChatResponse;
use tekmeris_core::sources::chunking::ChunkDraft;
use tekmeris_core::tools::ToolContext;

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

fn delete_request(uri: &str) -> Request<Body> {
    Request::builder()
        .method("DELETE")
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}

/// A project with a fast model configured, so generation always has a
/// model to resolve.
async fn setup_project(app: &TestApp) -> String {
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
            json!({ "provider_id": provider_id, "name": "qwen", "role": "fast" }),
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
            json!({ "name": "Gedächtnisprojekt", "mode": "learn", "fast_model_id": model_id }),
        ))
        .await
        .unwrap();
    body_json(resp).await["id"].as_str().unwrap().to_string()
}

const CHUNK_A1: &str = "Das Gedächtnis speichert Informationen in mehreren Phasen.";
const CHUNK_A2: &str = "Wiederholung festigt Gedächtnisinhalte über die Zeit.";

/// A source that is `ready` with two chunks on distinct pages, so
/// generation has something grounded to work with.
async fn create_ready_source(app: &TestApp, project_id: &str) -> String {
    let source = db_sources::create(
        &app.state.pool,
        project_id,
        "pdf",
        "Gedächtnisforschung",
        None,
    )
    .await
    .unwrap();
    let drafts = vec![
        ChunkDraft {
            ordinal: 0,
            text: CHUNK_A1.to_string(),
            page_from: Some(1),
            page_to: Some(1),
            section: None,
            token_count: 10,
        },
        ChunkDraft {
            ordinal: 1,
            text: CHUNK_A2.to_string(),
            page_from: Some(2),
            page_to: Some(2),
            section: None,
            token_count: 10,
        },
    ];
    db_sources::replace_chunks(&app.state.pool, &source.id, &drafts)
        .await
        .unwrap();
    db_sources::set_status(&app.state.pool, &source.id, "ready", None)
        .await
        .unwrap();
    source.id
}

#[tokio::test]
async fn notes_crud_lifecycle() {
    let app = build(None).await;
    let project_id = setup_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/notes"),
            json!({ "title": "Erste Notiz", "body": "Inhalt" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let note = body_json(resp).await;
    let note_id = note["id"].as_str().unwrap().to_string();
    assert_eq!(note["kind"], "note");

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/projects/{project_id}/notes")))
        .await
        .unwrap();
    let list = body_json(resp).await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/notes/{note_id}"),
            json!({ "body": "Neuer Inhalt" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_json(resp).await["body"], "Neuer Inhalt");

    let resp = app
        .router
        .clone()
        .oneshot(delete_request(&format!("/api/notes/{note_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/notes/{note_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn card_create_due_review_and_stats() {
    let app = build(None).await;
    let project_id = setup_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/cards"),
            json!({ "front": "Frage", "back": "Antwort" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let card_id = body_json(resp).await["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/projects/{project_id}/cards?due=true"
        )))
        .await
        .unwrap();
    let due_list = body_json(resp).await;
    assert_eq!(due_list.as_array().unwrap().len(), 1);

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/cards/{card_id}/review"),
            json!({ "rating": 3 }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let reviewed = body_json(resp).await;
    assert_eq!(reviewed["fsrs_state"]["state"], "review");
    assert_eq!(reviewed["fsrs_state"]["reps"], 1);

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/projects/{project_id}/cards?due=true"
        )))
        .await
        .unwrap();
    let due_list = body_json(resp).await;
    assert_eq!(
        due_list.as_array().unwrap().len(),
        0,
        "card just reviewed Good should not be due again immediately"
    );

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/projects/{project_id}/cards/stats"
        )))
        .await
        .unwrap();
    let stats = body_json(resp).await;
    assert_eq!(stats["total"], 1);
    assert_eq!(stats["due"], 0);
    assert_eq!(stats["review"], 1);

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/cards/{card_id}/review"),
            json!({ "rating": 5 }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/cards/{card_id}/preview")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let preview = body_json(resp).await;
    assert!(preview["again"].as_str().unwrap() <= preview["easy"].as_str().unwrap());
}

#[tokio::test]
async fn generation_endpoints_use_the_mock_model_and_ground_their_output() {
    let app = build(None).await;
    let project_id = setup_project(&app).await;
    let source_id = create_ready_source(&app, &project_id).await;

    app.mock.push_response(ChatResponse {
        content: serde_json::to_string(&json!({
            "title": "Zusammenfassung",
            "paragraphs": [
                { "text": "Das Gedächtnis arbeitet in Phasen und wird durch Wiederholung gefestigt.", "refs": ["A1", "A2"] }
            ]
        }))
        .unwrap(),
        ..Default::default()
    });
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/learn/summary"),
            json!({ "source_id": source_id }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let note = body_json(resp).await;
    assert_eq!(note["kind"], "summary");
    let refs = note["source_refs"].as_array().unwrap();
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[0]["page_from"], 1);

    app.mock.push_response(ChatResponse {
        content: serde_json::to_string(&json!([
            { "front": "Was festigt Gedächtnisinhalte?", "back": "Wiederholung", "ref": "A2", "quote": CHUNK_A2 },
            { "front": "Fehlender Bezug", "back": "x", "ref": "A9", "quote": "egal" },
        ]))
        .unwrap(),
        ..Default::default()
    });
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/learn/flashcards"),
            json!({ "source_id": source_id, "count": 2 }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let flashcards = body_json(resp).await;
    assert_eq!(flashcards["requested"], 2);
    assert_eq!(flashcards["created"], 1);
    assert_eq!(flashcards["dropped"], 1);
    let card = &flashcards["cards"][0];
    assert_eq!(card["source_refs"][0]["quote"], CHUNK_A2);
    assert_eq!(card["source_refs"][0]["page_from"], 2);

    app.mock.push_response(ChatResponse {
        content: serde_json::to_string(&json!([
            {
                "question": "Was speichert Informationen in Phasen?",
                "options": ["Das Gedächtnis", "Der Bizeps", "Das Wetter", "Der Kalender"],
                "correct_index": 0,
                "explanation": "Siehe Ausschnitt A1.",
                "ref": "A1",
                "quote": "eine Formulierung, die so nicht im Text steht",
            },
            {
                "question": "Ungültige Frage",
                "options": ["a", "b"],
                "correct_index": 0,
                "ref": "A1",
            },
        ]))
        .unwrap(),
        ..Default::default()
    });
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/learn/quiz"),
            json!({ "source_id": source_id, "count": 2 }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let quiz = body_json(resp).await;
    assert_eq!(quiz["requested"], 2);
    assert_eq!(quiz["created"], 1);
    assert_eq!(quiz["dropped"], 1);
    let question = &quiz["quiz"]["questions"][0];
    // the quote didn't occur in the chunk, so it is dropped but the ref stays
    assert_eq!(question["source_ref"]["quote"], serde_json::Value::Null);
    assert_eq!(question["source_ref"]["page_from"], 1);
}

#[tokio::test]
async fn invalid_then_valid_json_is_repaired_with_one_retry() {
    let app = build(None).await;
    let project_id = setup_project(&app).await;
    let source_id = create_ready_source(&app, &project_id).await;

    app.mock.push_response(ChatResponse {
        content: "das ist kein json".to_string(),
        ..Default::default()
    });
    app.mock.push_response(ChatResponse {
        content: format!(
            "```json\n{}\n```",
            json!({
                "title": "Zusammenfassung",
                "paragraphs": [{ "text": "Wiederholung festigt das Gedächtnis.", "refs": ["A2"] }]
            })
        ),
        ..Default::default()
    });

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/learn/summary"),
            json!({ "source_id": source_id }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let note = body_json(resp).await;
    assert_eq!(note["source_refs"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn deleting_a_source_keeps_notes_and_cards_readable() {
    let app = build(None).await;
    let project_id = setup_project(&app).await;
    let source_id = create_ready_source(&app, &project_id).await;

    app.mock.push_response(ChatResponse {
        content: serde_json::to_string(&json!({
            "title": "Zusammenfassung",
            "paragraphs": [{ "text": "Text.", "refs": ["A1"] }]
        }))
        .unwrap(),
        ..Default::default()
    });
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/learn/summary"),
            json!({ "source_id": source_id }),
        ))
        .await
        .unwrap();
    let note = body_json(resp).await;
    let note_id = note["id"].as_str().unwrap().to_string();
    let stored_title = note["source_refs"][0]["source_title"].clone();

    let resp = app
        .router
        .clone()
        .oneshot(delete_request(&format!("/api/sources/{source_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/notes/{note_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let note_after = body_json(resp).await;
    assert_eq!(note_after["source_id"], serde_json::Value::Null);
    assert_eq!(note_after["source_refs"][0]["source_title"], stored_title);
}

#[tokio::test]
async fn the_three_learn_tools_work_through_the_registry() {
    let app = build(None).await;
    let project_id = setup_project(&app).await;
    let source_id = create_ready_source(&app, &project_id).await;
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ToolContext {
        state: &app.state,
        project_id: &project_id,
        chat_id: "chat-1",
        citations: &citations,
    };

    let chunks = db_sources::list_chunks(&app.state.pool, &source_id, 0, 10)
        .await
        .unwrap();
    let note_tool = app.state.tools.clone().get("create_note").unwrap();
    let output = note_tool
        .call(
            &ctx,
            json!({ "title": "Notiz per Werkzeug", "body": "Inhalt", "chunk_ids": [chunks[0].id] }),
        )
        .await
        .unwrap();
    assert!(output.content.contains("angelegt"));

    app.mock.push_response(ChatResponse {
        content: serde_json::to_string(&json!([
            { "front": "F", "back": "A", "ref": "A1", "quote": CHUNK_A1 }
        ]))
        .unwrap(),
        ..Default::default()
    });
    let flashcards_tool = app.state.tools.clone().get("create_flashcards").unwrap();
    let output = flashcards_tool
        .call(&ctx, json!({ "source_id": source_id, "count": 1 }))
        .await
        .unwrap();
    assert!(output.data["created"] == 1);

    app.mock.push_response(ChatResponse {
        content: serde_json::to_string(&json!([
            {
                "question": "Q",
                "options": ["a", "b", "c", "d"],
                "correct_index": 1,
                "ref": "A1",
            }
        ]))
        .unwrap(),
        ..Default::default()
    });
    let quiz_tool = app.state.tools.clone().get("create_quiz").unwrap();
    let output = quiz_tool
        .call(&ctx, json!({ "source_id": source_id, "count": 1 }))
        .await
        .unwrap();
    assert!(output.data["created"] == 1);
}
