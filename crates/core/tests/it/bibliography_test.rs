use crate::common;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use common::{body_json, build, TestApp};
use tekmeris_core::db::sources as db_sources;
use tekmeris_core::harness::citations::CitationRegistry;
use tekmeris_core::literature;
use tekmeris_core::tools::ToolContext;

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

async fn create_project(app: &TestApp, citation_style: Option<&str>) -> String {
    let mut body = json!({ "name": "Stadtklima-Projekt" });
    if let Some(style) = citation_style {
        body["citation_style"] = json!(style);
    }
    let resp = app
        .router
        .clone()
        .oneshot(json_request("POST", "/api/projects", body))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await["id"].as_str().unwrap().to_string()
}

/// Imports one reference-only bibliographic source through the
/// production literature import path (no PDF fetch, no network).
async fn import_source(
    app: &TestApp,
    project_id: &str,
    title: &str,
    family: &str,
    given: &str,
    year: i32,
    doi: &str,
) {
    let record = json!({
        "title": title,
        "authors": [{ "family": family, "given": given }],
        "year": year,
        "doi": doi,
        "venue": "Zeitschrift für Stadtforschung",
        "kind": "article",
    });
    let lit_record: literature::LitRecord = serde_json::from_value(record).unwrap();
    literature::import_record(&app.state, project_id, &lit_record, false)
        .await
        .expect("import should succeed");
}

#[tokio::test]
async fn bibliography_routes_list_only_the_bibliographic_sources_in_the_project_style() {
    let app = build(None).await;
    let project_id = create_project(&app, Some("chicago-author-date")).await;

    import_source(
        &app,
        &project_id,
        "Das Klima der Stadt",
        "Schmidt",
        "Anna",
        2020,
        "10.1/klima",
    )
    .await;
    import_source(
        &app,
        &project_id,
        "Gedächtnis und Aufbewahrung",
        "Weber",
        "Jan",
        2018,
        "10.1/gedaechtnis",
    )
    .await;
    import_source(
        &app,
        &project_id,
        "Über Straßen und Städte",
        "Weiß",
        "Lea",
        2022,
        "10.1/strassen",
    )
    .await;

    // A plain upload without any bibliographic metadata must not show up.
    db_sources::create(
        &app.state.pool,
        &project_id,
        "pdf",
        "Hochgeladene Datei ohne Metadaten",
        None,
    )
    .await
    .expect("insert plain source");

    // Default: the project's own citation style.
    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/projects/{project_id}/bibliography"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["style"], "chicago-author-date");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    let titles: Vec<String> = entries
        .iter()
        .map(|e| e["text"].as_str().unwrap().to_string())
        .collect();
    assert!(titles.iter().any(|t| t.contains("Schmidt")));
    assert!(titles.iter().any(|t| t.contains("Weber")));
    assert!(titles
        .iter()
        .any(|t| t.contains("Weiß") || t.contains("Wei")));
    assert!(!titles
        .iter()
        .any(|t| t.contains("Hochgeladene Datei ohne Metadaten")));

    // ?style= switches the style.
    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/projects/{project_id}/bibliography?style=ieee"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["style"], "ieee");
    assert_eq!(body["entries"].as_array().unwrap().len(), 3);

    // .bib route: headers and unique citekeys, no plain upload.
    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/projects/{project_id}/bibliography.bib"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/x-bibtex; charset=utf-8"
    );
    let disposition = resp
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(disposition.starts_with("attachment; filename=\"stadtklima-projekt.bib\""));
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert_eq!(text.matches("@article{").count(), 3);
    assert!(!text.contains("Hochgeladene Datei ohne Metadaten"));

    // Tool: same three entries, through the registry.
    let tool = app.state.tools.clone().get("zotero_bibliography").unwrap();
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ToolContext {
        state: &app.state,
        project_id: &project_id,
        chat_id: "chat-1",
        citations: &citations,
    };
    let output = tool.call(&ctx, json!({})).await.unwrap();
    assert!(output.content.contains("Schmidt"));
    assert!(output.content.contains("Weber"));
    assert!(!output.content.contains("Hochgeladene Datei ohne Metadaten"));
}

#[tokio::test]
async fn bibliography_defaults_to_apa_when_the_project_has_no_citation_style() {
    let app = build(None).await;
    let project_id = create_project(&app, None).await;

    import_source(
        &app,
        &project_id,
        "Ein Beitrag",
        "Müller",
        "Tom",
        2021,
        "10.1/beitrag",
    )
    .await;

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/projects/{project_id}/bibliography"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["style"], "apa");
    assert_eq!(body["entries"].as_array().unwrap().len(), 1);
}
