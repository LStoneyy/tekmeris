use crate::common;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use common::{body_json, build, TestApp};
use tekmeris_core::harness::citations::CitationRegistry;
use tekmeris_core::tools::{ToolContext, ToolError};
use tekmeris_core::web::{MockSearchProvider, SearchResult};

fn get_request(uri: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}

fn json_request(method: &str, uri: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn multipart_request(uri: &str, filename: &str, bytes: &[u8]) -> Request<Body> {
    let boundary = "tekmeris-tools-test-boundary";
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

async fn create_project(app: &TestApp) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/projects",
            json!({ "name": "Tools Test Project" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await["id"].as_str().unwrap().to_string()
}

async fn wait_for_ready(app: &TestApp, source_id: &str) -> serde_json::Value {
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

async fn upload_markdown(
    app: &TestApp,
    project_id: &str,
    filename: &str,
    markdown: &str,
) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(multipart_request(
            &format!("/api/projects/{project_id}/sources"),
            filename,
            markdown.as_bytes(),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let id = body_json(resp).await["id"].as_str().unwrap().to_string();
    let body = wait_for_ready(app, &id).await;
    assert_eq!(
        body["status"], "ready",
        "source {filename} should ingest cleanly"
    );
    id
}

const MIETRECHT_MD: &str = "# Mietrecht\n\nDer Vermieter muss die Mietsache in einem vertragsgemaessen Zustand ueberlassen. Kuendigungsfristen im Mietrecht sind gesetzlich geregelt und schuetzen den Mieter vor kurzfristigem Verlust der Wohnung.\n";

fn ctx<'a>(
    state: &'a tekmeris_core::AppState,
    project_id: &'a str,
    citations: &'a tokio::sync::Mutex<CitationRegistry>,
) -> ToolContext<'a> {
    ToolContext {
        state,
        project_id,
        chat_id: "chat-1",
        citations,
    }
}

#[tokio::test]
async fn search_sources_returns_labelled_excerpts_with_page_and_section() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    let registry = app.state.tools.clone();
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let tool_ctx = ctx(&app.state, &project_id, &citations);

    let execution = registry
        .execute(
            &["search_sources"],
            "search_sources",
            r#"{"query": "Kuendigungsfrist Mietrecht"}"#,
            &tool_ctx,
        )
        .await;

    let output = execution.result.expect("search_sources should succeed");
    assert!(
        output.content.contains("[S1]"),
        "content was: {}",
        output.content
    );
    assert!(output.content.contains("Mietrecht"));
    assert!(!output.citations.is_empty());
    let first = &output.citations[0];
    assert_eq!(first.label, "S1");
    assert_eq!(first.section.as_deref(), Some("Mietrecht"));
    assert!(output.summary.contains("Fundstellen"));
}

#[tokio::test]
async fn search_sources_assigns_the_same_label_on_a_second_call() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    let registry = app.state.tools.clone();
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let tool_ctx = ctx(&app.state, &project_id, &citations);

    let first = registry
        .execute(
            &["search_sources"],
            "search_sources",
            r#"{"query": "Kuendigungsfrist"}"#,
            &tool_ctx,
        )
        .await
        .result
        .expect("first search should succeed");
    let second = registry
        .execute(
            &["search_sources"],
            "search_sources",
            r#"{"query": "Kuendigungsfrist"}"#,
            &tool_ctx,
        )
        .await
        .result
        .expect("second search should succeed");

    assert_eq!(first.citations[0].label, second.citations[0].label);
    assert_eq!(first.citations[0].chunk_id, second.citations[0].chunk_id);
}

#[tokio::test]
async fn search_sources_reports_no_hits_in_plain_german() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let registry = app.state.tools.clone();
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let tool_ctx = ctx(&app.state, &project_id, &citations);

    let output = registry
        .execute(
            &["search_sources"],
            "search_sources",
            r#"{"query": "irrelevant"}"#,
            &tool_ctx,
        )
        .await
        .result
        .expect("empty search still succeeds");

    assert_eq!(
        output.content,
        "Keine passenden Stellen in den Projektquellen gefunden."
    );
    assert!(output.citations.is_empty());
}

#[tokio::test]
async fn web_search_formats_numbered_results_and_points_at_web_fetch() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let mut state = app.state.clone();
    state.search_override = Some(std::sync::Arc::new(MockSearchProvider::new(vec![
        SearchResult {
            title: "Mietrecht Ratgeber".to_string(),
            url: "https://example.com/mietrecht".to_string(),
            snippet: "Alles rund ums Mietrecht.".to_string(),
            engine: None,
            published: None,
        },
    ])));

    let registry = state.tools.clone();
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let tool_ctx = ctx(&state, &project_id, &citations);

    let output = registry
        .execute(
            &["web_search"],
            "web_search",
            r#"{"query": "Mietrecht"}"#,
            &tool_ctx,
        )
        .await
        .result
        .expect("web_search should succeed");

    assert!(output
        .content
        .contains("1. Mietrecht Ratgeber — https://example.com/mietrecht"));
    assert!(output.content.contains("Alles rund ums Mietrecht."));
    assert!(output.content.contains("web_fetch"));
    assert!(output.citations.is_empty());
}

#[tokio::test]
async fn web_search_without_a_configured_backend_fails_with_german_message() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let registry = app.state.tools.clone();
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let tool_ctx = ctx(&app.state, &project_id, &citations);

    let result = registry
        .execute(
            &["web_search"],
            "web_search",
            r#"{"query": "Mietrecht"}"#,
            &tool_ctx,
        )
        .await
        .result;

    match result {
        Err(ToolError::Failed(message)) => {
            assert!(message.contains("Websuche"), "message was: {message}");
        }
        other => panic!("expected ToolError::Failed, got {other:?}"),
    }
}

#[tokio::test]
async fn execute_rejects_a_tool_outside_the_modes_allow_list() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let registry = app.state.tools.clone();
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let tool_ctx = ctx(&app.state, &project_id, &citations);

    let execution = registry
        .execute(
            &["search_sources"],
            "web_fetch",
            r#"{"url": "https://example.com"}"#,
            &tool_ctx,
        )
        .await;

    assert!(matches!(execution.result, Err(ToolError::NotAllowed(_))));
}

#[tokio::test]
async fn execute_rejects_missing_required_argument_without_calling_the_tool() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let registry = app.state.tools.clone();
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let tool_ctx = ctx(&app.state, &project_id, &citations);

    let execution = registry
        .execute(&["search_sources"], "search_sources", r#"{}"#, &tool_ctx)
        .await;

    match execution.result {
        Err(ToolError::InvalidArguments(message)) => assert!(message.contains("query")),
        other => panic!("expected ToolError::InvalidArguments, got {other:?}"),
    }
}

#[tokio::test]
async fn execute_rejects_wrong_argument_type_without_calling_the_tool() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let registry = app.state.tools.clone();
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let tool_ctx = ctx(&app.state, &project_id, &citations);

    let execution = registry
        .execute(
            &["search_sources"],
            "search_sources",
            r#"{"query": 12345}"#,
            &tool_ctx,
        )
        .await;

    assert!(matches!(
        execution.result,
        Err(ToolError::InvalidArguments(_))
    ));
}

#[tokio::test]
async fn execute_rejects_limit_out_of_range_without_calling_the_tool() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let registry = app.state.tools.clone();
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let tool_ctx = ctx(&app.state, &project_id, &citations);

    let execution = registry
        .execute(
            &["search_sources"],
            "search_sources",
            r#"{"query": "Miete", "limit": 50}"#,
            &tool_ctx,
        )
        .await;

    assert!(matches!(
        execution.result,
        Err(ToolError::InvalidArguments(_))
    ));
}
