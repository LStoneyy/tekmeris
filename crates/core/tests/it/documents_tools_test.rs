//! Tests for the document tools (`list_documents`, `read_document`,
//! `create_document`, `update_document`, `replace_in_document`,
//! `edit_slide`, `add_slide`, `remove_slide`): most call a tool directly
//! through its `Tool::call`, exactly the way `run_turn` does once the
//! registry has validated the arguments; one goes through a full chat
//! turn with a scripted tool call to check the SSE `asset` event and the
//! message's linked asset.

use crate::common;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use common::{body_json, body_text, build, TestApp};
use tekmeris_core::docs::outline::{OutlineSlide, SlideOutline};
use tekmeris_core::docs::service;
use tekmeris_core::harness::citations::CitationRegistry;
use tekmeris_core::tools::{ToolContext, ToolError};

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

async fn create_project(app: &TestApp) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/projects",
            json!({ "name": "Dokumenten-Werkzeuge" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await["id"].as_str().unwrap().to_string()
}

/// Splits a collected `text/event-stream` body into `(event_name, data_json)`
/// pairs in the order they appeared. Same helper `chat_sse_test.rs` has;
/// kept local since integration test files don't share non-`common` code.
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

fn minimal_outline() -> SlideOutline {
    SlideOutline {
        title: "Foliensatz".to_string(),
        subtitle: None,
        slides: vec![
            OutlineSlide {
                title: "Folie eins".to_string(),
                key_message: Some("Kernaussage eins".to_string()),
                bullets: vec!["Punkt A".to_string(), "Punkt B".to_string()],
                source_refs: vec![],
                notes: None,
            },
            OutlineSlide {
                title: "Folie zwei".to_string(),
                key_message: None,
                bullets: vec!["Punkt C".to_string()],
                source_refs: vec![],
                notes: Some("Notiz".to_string()),
            },
        ],
    }
}

fn ctx<'a>(
    app: &'a TestApp,
    project_id: &'a str,
    citations: &'a tokio::sync::Mutex<CitationRegistry>,
) -> ToolContext<'a> {
    ToolContext {
        state: &app.state,
        project_id,
        chat_id: "chat-1",
        citations,
    }
}

const TYPST_SOURCE: &str = "= Titel\nEin Absatz Text.\n";

#[tokio::test]
async fn create_document_typst_creates_a_ready_version() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);

    let tool = app.state.tools.get("create_document").unwrap();
    let output = tool
        .call(
            &ctx,
            json!({ "kind": "typst", "title": "Mein Dokument", "source": TYPST_SOURCE }),
        )
        .await
        .unwrap();

    assert!(output.content.contains("angelegt"));
    assert!(output.content.contains("erfolgreich"));
    assert_eq!(output.data["kind"], "typst");
    assert_eq!(output.data["version"], 1);
    assert_eq!(output.data["status"], "ready");
}

#[tokio::test]
async fn create_document_latex_starts_rendering_in_the_background() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);

    let tool = app.state.tools.get("create_document").unwrap();
    let output = tool
        .call(
            &ctx,
            json!({ "kind": "latex", "title": "LaTeX-Dokument", "source": "\\documentclass{article}\\begin{document}Hallo\\end{document}" }),
        )
        .await
        .unwrap();

    assert_eq!(output.data["kind"], "latex");
    assert_eq!(output.data["status"], "rendering");
    assert!(output.content.contains("Hintergrund"));
}

#[tokio::test]
async fn create_document_rejects_an_unknown_kind() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);

    let tool = app.state.tools.get("create_document").unwrap();
    let err = tool
        .call(&ctx, json!({ "kind": "docx", "title": "x", "source": "x" }))
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::InvalidArguments(_)));
}

#[tokio::test]
async fn list_documents_reports_every_document_in_the_project() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);

    let list_tool = app.state.tools.get("list_documents").unwrap();
    let empty = list_tool.call(&ctx, json!({})).await.unwrap();
    assert!(empty.content.contains("Keine Dokumente"));
    assert_eq!(empty.data.as_array().unwrap().len(), 0);

    service::create_typst_asset(
        &app.state,
        &project_id,
        "Erstes Dokument",
        TYPST_SOURCE,
        None,
    )
    .await
    .unwrap();

    let output = list_tool.call(&ctx, json!({})).await.unwrap();
    assert!(output.content.contains("1 Dokumente"));
    let docs = output.data.as_array().unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["title"], "Erstes Dokument");
    assert_eq!(docs[0]["kind"], "typst");
    assert_eq!(docs[0]["status"], "ready");
}

#[tokio::test]
async fn read_document_rejects_an_asset_from_another_project() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let other_project_id = create_project(&app).await;
    let created =
        service::create_typst_asset(&app.state, &other_project_id, "Fremd", TYPST_SOURCE, None)
            .await
            .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("read_document").unwrap();
    let err = tool
        .call(&ctx, json!({ "document_id": created.asset.id }))
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "Dokument nicht gefunden.");
}

#[tokio::test]
async fn read_document_returns_the_current_versions_source_by_default() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let created =
        service::create_typst_asset(&app.state, &project_id, "Mein Dokument", TYPST_SOURCE, None)
            .await
            .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("read_document").unwrap();
    let output = tool
        .call(&ctx, json!({ "document_id": created.asset.id }))
        .await
        .unwrap();
    assert!(output.content.contains(TYPST_SOURCE.trim()));
    assert_eq!(output.data["version"], 1);
}

#[tokio::test]
async fn read_document_renders_a_pptx_outline_as_a_numbered_list() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let outline = minimal_outline();
    let created =
        service::create_pptx_asset(&app.state, &project_id, &outline.title, &outline, None)
            .await
            .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("read_document").unwrap();
    let output = tool
        .call(&ctx, json!({ "document_id": created.asset.id }))
        .await
        .unwrap();

    assert!(output.content.contains("Folie 1: Folie eins"));
    assert!(output.content.contains("Kernaussage eins"));
    assert!(output.content.contains("Punkt A"));
    assert!(output.content.contains("Folie 2: Folie zwei"));
    assert!(output.content.contains("Notiz"));
}

#[tokio::test]
async fn update_document_adds_a_new_version_with_the_given_source() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let created =
        service::create_typst_asset(&app.state, &project_id, "Mein Dokument", TYPST_SOURCE, None)
            .await
            .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("update_document").unwrap();
    let output = tool
        .call(
            &ctx,
            json!({ "document_id": created.asset.id, "source": "= Neuer Titel\n", "note": "Kürzer" }),
        )
        .await
        .unwrap();
    assert_eq!(output.data["version"], 2);
    assert!(output.content.contains("aktualisiert"));

    let read_tool = app.state.tools.get("read_document").unwrap();
    let read = read_tool
        .call(&ctx, json!({ "document_id": created.asset.id }))
        .await
        .unwrap();
    assert!(read.content.contains("Neuer Titel"));
}

#[tokio::test]
async fn update_document_rejects_a_pptx_asset() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let outline = minimal_outline();
    let created =
        service::create_pptx_asset(&app.state, &project_id, &outline.title, &outline, None)
            .await
            .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("update_document").unwrap();
    let err = tool
        .call(
            &ctx,
            json!({ "document_id": created.asset.id, "source": "irrelevant" }),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("edit_slide"));
}

#[tokio::test]
async fn replace_in_document_rejects_zero_matches() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let created =
        service::create_typst_asset(&app.state, &project_id, "Mein Dokument", TYPST_SOURCE, None)
            .await
            .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("replace_in_document").unwrap();
    let err = tool
        .call(
            &ctx,
            json!({ "document_id": created.asset.id, "find": "nicht vorhanden", "replace": "x" }),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("0-mal"));
}

#[tokio::test]
async fn replace_in_document_rejects_multiple_matches() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let created = service::create_typst_asset(
        &app.state,
        &project_id,
        "Mein Dokument",
        "Absatz Absatz",
        None,
    )
    .await
    .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("replace_in_document").unwrap();
    let err = tool
        .call(
            &ctx,
            json!({ "document_id": created.asset.id, "find": "Absatz", "replace": "x" }),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("2-mal"));
}

#[tokio::test]
async fn replace_in_document_replaces_the_single_match() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let created =
        service::create_typst_asset(&app.state, &project_id, "Mein Dokument", TYPST_SOURCE, None)
            .await
            .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("replace_in_document").unwrap();
    let output = tool
        .call(
            &ctx,
            json!({ "document_id": created.asset.id, "find": "Ein Absatz Text.", "replace": "Ein neuer Absatz." }),
        )
        .await
        .unwrap();
    assert_eq!(output.data["version"], 2);

    let read_tool = app.state.tools.get("read_document").unwrap();
    let read = read_tool
        .call(&ctx, json!({ "document_id": created.asset.id }))
        .await
        .unwrap();
    assert!(read.content.contains("Ein neuer Absatz."));
    assert!(!read.content.contains("Ein Absatz Text."));
}

#[tokio::test]
async fn edit_slide_changes_only_the_given_fields() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let outline = minimal_outline();
    let created =
        service::create_pptx_asset(&app.state, &project_id, &outline.title, &outline, None)
            .await
            .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("edit_slide").unwrap();
    let output = tool
        .call(
            &ctx,
            json!({ "document_id": created.asset.id, "slide": 1, "title": "Geänderter Titel" }),
        )
        .await
        .unwrap();
    assert_eq!(output.data["version"], 2);

    let read_tool = app.state.tools.get("read_document").unwrap();
    let read = read_tool
        .call(
            &ctx,
            json!({ "document_id": created.asset.id, "version": 2 }),
        )
        .await
        .unwrap();
    assert!(read.content.contains("Folie 1: Geänderter Titel"));
    // Untouched fields of slide 1 survive the edit.
    assert!(read.content.contains("Kernaussage eins"));
    assert!(read.content.contains("Punkt A"));
    // Slide 2 is untouched.
    assert!(read.content.contains("Folie 2: Folie zwei"));
}

#[tokio::test]
async fn edit_slide_rejects_an_out_of_range_slide() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let outline = minimal_outline();
    let created =
        service::create_pptx_asset(&app.state, &project_id, &outline.title, &outline, None)
            .await
            .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("edit_slide").unwrap();
    let err = tool
        .call(
            &ctx,
            json!({ "document_id": created.asset.id, "slide": 5, "title": "x" }),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("existiert nicht"));
}

#[tokio::test]
async fn edit_slide_surfaces_a_validation_error() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let outline = minimal_outline();
    let created =
        service::create_pptx_asset(&app.state, &project_id, &outline.title, &outline, None)
            .await
            .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("edit_slide").unwrap();
    let too_many_bullets: Vec<String> = (0..9).map(|i| format!("Punkt {i}")).collect();
    let err = tool
        .call(
            &ctx,
            json!({ "document_id": created.asset.id, "slide": 1, "bullets": too_many_bullets }),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("höchstens 8 Stichpunkte"));
}

#[tokio::test]
async fn add_slide_inserts_at_the_given_position() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let outline = minimal_outline();
    let created =
        service::create_pptx_asset(&app.state, &project_id, &outline.title, &outline, None)
            .await
            .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("add_slide").unwrap();
    let output = tool
        .call(
            &ctx,
            json!({
                "document_id": created.asset.id,
                "after": 0,
                "title": "Neue erste Folie",
                "bullets": ["Neuer Punkt"],
            }),
        )
        .await
        .unwrap();
    assert_eq!(output.data["version"], 2);

    let read_tool = app.state.tools.get("read_document").unwrap();
    let read = read_tool
        .call(
            &ctx,
            json!({ "document_id": created.asset.id, "version": 2 }),
        )
        .await
        .unwrap();
    assert!(read.content.contains("Folie 1: Neue erste Folie"));
    assert!(read.content.contains("Folie 2: Folie eins"));
    assert!(read.content.contains("Folie 3: Folie zwei"));
}

#[tokio::test]
async fn remove_slide_removes_the_given_slide() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let outline = minimal_outline();
    let created =
        service::create_pptx_asset(&app.state, &project_id, &outline.title, &outline, None)
            .await
            .unwrap();

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ctx(&app, &project_id, &citations);
    let tool = app.state.tools.get("remove_slide").unwrap();
    let output = tool
        .call(&ctx, json!({ "document_id": created.asset.id, "slide": 1 }))
        .await
        .unwrap();
    assert_eq!(output.data["version"], 2);

    let read_tool = app.state.tools.get("read_document").unwrap();
    let read = read_tool
        .call(
            &ctx,
            json!({ "document_id": created.asset.id, "version": 2 }),
        )
        .await
        .unwrap();
    assert!(!read.content.contains("Folie eins"));
    assert!(read.content.contains("Folie 1: Folie zwei"));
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

    (project_id, chat_id)
}

#[tokio::test]
async fn edit_slide_through_a_chat_turn_emits_an_asset_event_and_links_it_to_the_message() {
    use tekmeris_core::llm::{ChatResponse, StreamEvent};

    let app = build(None).await;
    let (project_id, chat_id) = setup_project_with_model(&app).await;
    let outline = minimal_outline();
    let created =
        service::create_pptx_asset(&app.state, &project_id, &outline.title, &outline, None)
            .await
            .unwrap();

    app.mock.push_stream(vec![
        Ok(StreamEvent::ToolCallDelta {
            index: 0,
            id: Some("call-1".into()),
            name: Some("edit_slide".into()),
            arguments_delta: format!(
                r#"{{"document_id": "{}", "slide": 1, "title": "Durch den Chat geändert"}}"#,
                created.asset.id
            ),
        }),
        Ok(StreamEvent::Done {
            finish_reason: Some("tool_calls".into()),
            usage: None,
        }),
    ]);
    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta("Fertig.".into())),
        Ok(StreamEvent::Done {
            finish_reason: Some("stop".into()),
            usage: None,
        }),
    ]);
    // In case verification makes an extra call.
    app.mock.push_response(ChatResponse {
        content: "ok".into(),
        ..Default::default()
    });

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/messages"),
            json!({ "content": "Ändere den Titel der ersten Folie." }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let asset_event = events
        .iter()
        .find(|(name, _)| name == "asset")
        .expect("an asset event");
    assert_eq!(asset_event.1["asset_id"], created.asset.id);
    assert_eq!(asset_event.1["version"], 2);
    assert_eq!(asset_event.1["kind"], "pptx");

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/chats/{chat_id}/messages")))
        .await
        .unwrap();
    let messages = body_json(resp).await;
    let messages = messages.as_array().unwrap();
    let assistant = messages.iter().find(|m| m["role"] == "assistant").unwrap();
    let assets = assistant["assets"].as_array().unwrap();
    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0]["asset_id"], created.asset.id);
    assert_eq!(assets[0]["version"], 2);

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/assets/{}/versions/2/source",
            created.asset.id
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let source = body_text(resp).await;
    assert!(source.contains("Durch den Chat geändert"));
}
