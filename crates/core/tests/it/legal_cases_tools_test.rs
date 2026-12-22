use std::sync::Arc;

use serde_json::json;

use crate::common::{self, FakeCaseLawProvider};
use tekmeris_core::harness::citations::CitationRegistry;
use tekmeris_core::tools::{
    legal_get_case::LegalGetCaseTool, legal_search_cases::LegalSearchCasesTool, Tool, ToolContext,
};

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

/// A `TestApp` whose `cases` provider is the fake instead of the real
/// Open Legal Data client, with the concrete provider kept alongside so
/// a test can flip it into "failing" mode.
async fn app_with_fake_cases() -> (common::TestApp, Arc<FakeCaseLawProvider>) {
    let mut app = common::build(None).await;
    let provider = Arc::new(FakeCaseLawProvider::new());
    app.state.cases = provider.clone();
    app.router = tekmeris_core::api::router(app.state.clone());
    (app, provider)
}

async fn create_project(app: &common::TestApp) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/projects")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(
                    json!({ "name": "Rechtsprechung Test" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    common::body_json(resp).await["id"]
        .as_str()
        .unwrap()
        .to_string()
}

use tower::ServiceExt;

#[tokio::test]
async fn legal_search_cases_returns_the_fixed_hit_on_the_happy_path() {
    let (app, _provider) = app_with_fake_cases().await;
    let project_id = create_project(&app).await;
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());

    let output = LegalSearchCasesTool
        .call(
            &ctx(&app.state, &project_id, &citations),
            json!({ "query": "Kleinunternehmer" }),
        )
        .await
        .unwrap();

    assert!(output.content.contains(FakeCaseLawProvider::ID));
    assert_eq!(output.data["hits"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn legal_search_cases_reports_the_provider_error() {
    let (app, provider) = app_with_fake_cases().await;
    let project_id = create_project(&app).await;
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    provider.set_failing(true);

    let err = LegalSearchCasesTool
        .call(
            &ctx(&app.state, &project_id, &citations),
            json!({ "query": "Kleinunternehmer" }),
        )
        .await
        .unwrap_err();

    assert!(matches!(err, tekmeris_core::tools::ToolError::Failed(_)));
}

#[tokio::test]
async fn legal_get_case_stores_the_decision_as_a_source_on_the_happy_path() {
    let (app, _provider) = app_with_fake_cases().await;
    let project_id = create_project(&app).await;
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());

    let output = LegalGetCaseTool
        .call(
            &ctx(&app.state, &project_id, &citations),
            json!({ "id": FakeCaseLawProvider::ID }),
        )
        .await
        .unwrap();

    assert!(output.content.contains("Die Klage wird abgewiesen."));
    assert!(output.data["source_id"].as_str().is_some());
    assert!(!output.citations.is_empty());
    assert!(
        output.content.contains("[S1]"),
        "content was: {}",
        output.content
    );
}

#[tokio::test]
async fn legal_get_case_reports_the_provider_error() {
    let (app, _provider) = app_with_fake_cases().await;
    let project_id = create_project(&app).await;
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());

    let err = LegalGetCaseTool
        .call(
            &ctx(&app.state, &project_id, &citations),
            json!({ "id": "does-not-exist" }),
        )
        .await
        .unwrap_err();

    assert!(matches!(err, tekmeris_core::tools::ToolError::Failed(_)));
}
