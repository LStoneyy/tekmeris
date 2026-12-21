use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use crate::common::{self, body_json, FakeLawProvider};
use tekmeris_core::harness::citations::CitationRegistry;
use tekmeris_core::legal;
use tekmeris_core::tools::{add_law::AddLawTool, search_sources::SearchSourcesTool, Tool};
use tekmeris_core::tools::{search_laws::SearchLawsTool, ToolContext};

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

/// A `TestApp` whose `laws` provider is the fixture-backed fake instead
/// of the real `gesetze-im-internet.de` client, with the concrete
/// provider kept alongside so a test can flip it into "changed" or
/// "failing" mode.
async fn app_with_fake_laws() -> (common::TestApp, Arc<FakeLawProvider>) {
    let mut app = common::build(None).await;
    let provider = Arc::new(FakeLawProvider::fixture());
    app.state.laws = provider.clone();
    app.router = tekmeris_core::api::router(app.state.clone());
    (app, provider)
}

async fn create_project(app: &common::TestApp) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/projects",
            json!({ "name": "Gesetze Test" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await["id"].as_str().unwrap().to_string()
}

async fn import_ustg(app: &common::TestApp, project_id: &str) -> serde_json::Value {
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/sources/law"),
            json!({ "slug": "ustg_1980" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await
}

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
async fn importing_a_law_creates_a_ready_source_with_absatz_sections() {
    let (app, _provider) = app_with_fake_laws().await;
    let project_id = create_project(&app).await;

    let source = import_ustg(&app, &project_id).await;
    assert_eq!(source["kind"], "law");
    assert_eq!(source["status"], "ready");
    let source_id = source["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/sources/{source_id}/chunks?limit=200"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let chunks = body_json(resp).await;
    let chunks = chunks.as_array().unwrap();

    let sections: Vec<&str> = chunks
        .iter()
        .filter_map(|c| c["section"].as_str())
        .collect();
    assert!(
        sections.contains(&"§ 19 Abs. 1"),
        "sections were: {sections:?}"
    );
    assert!(
        sections.contains(&"§ 14 Abs. 4"),
        "sections were: {sections:?}"
    );

    let abs4 = chunks
        .iter()
        .find(|c| c["section"] == "§ 14 Abs. 4")
        .expect("§ 14 Abs. 4 chunk");
    assert!(abs4["text"].as_str().unwrap().contains("Steuernummer"));
}

#[tokio::test]
async fn importing_the_same_law_twice_returns_the_same_source() {
    let (app, _provider) = app_with_fake_laws().await;
    let project_id = create_project(&app).await;

    let first = import_ustg(&app, &project_id).await;
    let second = import_ustg(&app, &project_id).await;
    assert_eq!(first["id"], second["id"]);
}

#[tokio::test]
async fn unknown_slug_is_rejected_with_a_german_404() {
    let (app, _provider) = app_with_fake_laws().await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/sources/law"),
            json!({ "slug": "unbekanntes-gesetz" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let body = body_json(resp).await;
    assert_eq!(
        body["error"]["message"],
        "Dieses Gesetz wurde nicht gefunden."
    );
}

#[tokio::test]
async fn invalid_slug_is_rejected() {
    let (app, _provider) = app_with_fake_laws().await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/sources/law"),
            json!({ "slug": "../etc/passwd" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn law_index_search_ranks_the_exact_slug_first() {
    let (app, _provider) = app_with_fake_laws().await;

    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/laws?query=UStG"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let hits = body_json(resp).await;
    let hits = hits.as_array().unwrap();
    assert!(!hits.is_empty());
    assert_eq!(hits[0]["slug"], "ustg_1980");
}

#[tokio::test]
async fn refresh_with_unchanged_build_date_only_bumps_checked_at() {
    let (app, _provider) = app_with_fake_laws().await;
    let project_id = create_project(&app).await;
    let source = import_ustg(&app, &project_id).await;
    let source_id = source["id"].as_str().unwrap().to_string();
    let checked_at_before = source["meta"]["law"]["checked_at"]
        .as_str()
        .unwrap()
        .to_string();

    tokio::time::sleep(std::time::Duration::from_millis(20)).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/sources/{source_id}/refresh-law"),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let refreshed = body_json(resp).await;
    let checked_at_after = refreshed["meta"]["law"]["checked_at"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(checked_at_before, checked_at_after);

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/sources/{source_id}/chunks?limit=200"
        )))
        .await
        .unwrap();
    let chunks_after = body_json(resp).await;
    assert!(chunks_after.as_array().unwrap().len() > 1);
}

#[tokio::test]
async fn refresh_with_a_changed_build_date_replaces_the_chunks() {
    let (app, provider) = app_with_fake_laws().await;
    let project_id = create_project(&app).await;
    let source = import_ustg(&app, &project_id).await;
    let source_id = source["id"].as_str().unwrap().to_string();

    provider.set_build_date("99999999999999");

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/sources/{source_id}/refresh-law"),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let refreshed = body_json(resp).await;
    assert_eq!(refreshed["meta"]["law"]["build_date"], "99999999999999");
}

#[tokio::test]
async fn a_failing_refresh_leaves_the_old_chunks_in_place() {
    let (app, provider) = app_with_fake_laws().await;
    let project_id = create_project(&app).await;
    let source = import_ustg(&app, &project_id).await;
    let source_id = source["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/sources/{source_id}/chunks?limit=200"
        )))
        .await
        .unwrap();
    let chunks_before = body_json(resp).await;
    let count_before = chunks_before.as_array().unwrap().len();

    provider.set_failing(true);

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/sources/{source_id}/refresh-law"),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/sources/{source_id}/chunks?limit=200"
        )))
        .await
        .unwrap();
    let chunks_after = body_json(resp).await;
    assert_eq!(chunks_after.as_array().unwrap().len(), count_before);
}

#[tokio::test]
async fn refresh_due_laws_pass_updates_unchanged_and_changed_laws_and_counts_failures() {
    let (app, provider) = app_with_fake_laws().await;
    let project_id = create_project(&app).await;
    import_ustg(&app, &project_id).await;

    // Immediately due, since `checked_at` was just set: a max_age of 0
    // means "always due".
    let summary = legal::refresh_due_laws(&app.state, std::time::Duration::ZERO).await;
    assert_eq!(summary.checked, 1);
    assert_eq!(summary.unchanged, 1);
    assert_eq!(summary.updated, 0);
    assert_eq!(summary.failed, 0);

    provider.set_build_date("changed-build-date");
    let summary = legal::refresh_due_laws(&app.state, std::time::Duration::ZERO).await;
    assert_eq!(summary.updated, 1);

    provider.set_failing(true);
    let summary = legal::refresh_due_laws(&app.state, std::time::Duration::ZERO).await;
    assert_eq!(summary.failed, 1);
}

#[tokio::test]
async fn search_laws_and_add_law_tools_work_through_the_registry() {
    let (app, _provider) = app_with_fake_laws().await;
    let project_id = create_project(&app).await;
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());

    let search_output = SearchLawsTool
        .call(
            &ctx(&app.state, &project_id, &citations),
            json!({ "query": "UStG" }),
        )
        .await
        .unwrap();
    assert!(search_output.content.contains("ustg_1980"));

    let add_output = AddLawTool
        .call(
            &ctx(&app.state, &project_id, &citations),
            json!({ "slug": "ustg_1980" }),
        )
        .await
        .unwrap();
    assert!(add_output.content.contains("importiert"));
    assert!(add_output.content.contains("Absätze"));
}

#[tokio::test]
async fn search_sources_finds_the_exact_absatz_for_a_designation_query() {
    let (app, _provider) = app_with_fake_laws().await;
    let project_id = create_project(&app).await;
    import_ustg(&app, &project_id).await;

    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let output = SearchSourcesTool
        .call(
            &ctx(&app.state, &project_id, &citations),
            json!({ "query": "§ 14 Abs. 4 UStG", "limit": 3 }),
        )
        .await
        .unwrap();

    assert!(
        output.content.contains("§ 14 Abs. 4"),
        "content was: {}",
        output.content
    );
    assert!(
        !output.content.contains("S. "),
        "law hits must not render a page number: {}",
        output.content
    );
    let first_line = output.content.lines().next().unwrap();
    assert!(
        first_line.contains("§ 14 Abs. 4"),
        "expected the first hit to be § 14 Abs. 4, got: {first_line}"
    );
}
