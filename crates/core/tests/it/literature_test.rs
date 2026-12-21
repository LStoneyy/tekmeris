use crate::common;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use common::{body_json, build, TestApp};
use tekmeris_core::db::settings;
use tekmeris_core::harness::citations::CitationRegistry;
use tekmeris_core::literature::{self, LiteratureBaseUrls};
use tekmeris_core::tools::ToolContext;
use tekmeris_core::web::FetchOptions;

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

async fn create_project(app: &TestApp) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/projects",
            json!({ "name": "Literature Test Project" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await["id"].as_str().unwrap().to_string()
}

/// Same pattern as `web_test.rs`'s `with_search_override`: a fresh
/// router built from a cloned state with the literature base URLs
/// pointed at mock servers instead of the real services.
fn with_literature_override(app: &TestApp, base_urls: LiteratureBaseUrls) -> axum::Router {
    let mut state = app.state.clone();
    state.literature_override = Some(base_urls);
    tekmeris_core::api::router(state)
}

fn empty_openalex_body() -> serde_json::Value {
    json!({ "results": [] })
}

fn empty_crossref_body() -> serde_json::Value {
    json!({ "message": { "items": [] } })
}

fn empty_semantic_scholar_body() -> serde_json::Value {
    json!({ "data": [] })
}

async fn start_empty_providers() -> (MockServer, MockServer, MockServer) {
    let openalex = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(empty_openalex_body()))
        .mount(&openalex)
        .await;

    let crossref = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(empty_crossref_body()))
        .mount(&crossref)
        .await;

    let semantic_scholar = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/graph/v1/paper/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(empty_semantic_scholar_body()))
        .mount(&semantic_scholar)
        .await;

    (openalex, crossref, semantic_scholar)
}

#[tokio::test]
async fn search_merges_providers_dedupes_by_doi_and_flags_in_project() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let openalex = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "title": "Stadtklima und Hitzeinseln",
                "doi": "https://doi.org/10.1/stadtklima",
                "publication_year": 2020,
                "type": "article",
                "authorships": [{"author": {"display_name": "Jane Doe"}}]
            }]
        })))
        .mount(&openalex)
        .await;

    let crossref = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": { "items": [{
                "DOI": "10.1/STADTKLIMA",
                "title": ["Stadtklima und Hitzeinseln"],
                "type": "journal-article"
            }, {
                "DOI": "10.2/other",
                "title": ["Ein anderes Thema"],
                "type": "journal-article"
            }] }
        })))
        .mount(&crossref)
        .await;

    let semantic_scholar = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/graph/v1/paper/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(empty_semantic_scholar_body()))
        .mount(&semantic_scholar)
        .await;

    let router = with_literature_override(
        &app,
        LiteratureBaseUrls {
            openalex: openalex.uri(),
            crossref: crossref.uri(),
            semantic_scholar: semantic_scholar.uri(),
            unpaywall: "http://127.0.0.1:1".to_string(),
        },
    );

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/literature/search",
            json!({ "query": "stadtklima", "project_id": project_id }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    let records = body["records"].as_array().unwrap();
    // The OpenAlex and Crossref hit for the same DOI merged into one
    // record; the unrelated Crossref-only hit stays separate.
    assert_eq!(records.len(), 2);
    let merged = records
        .iter()
        .find(|r| r["doi"] == "10.1/stadtklima")
        .expect("merged record present");
    assert_eq!(merged["title"], "Stadtklima und Hitzeinseln");
    let providers: Vec<&str> = merged["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    assert!(providers.contains(&"openalex"));
    assert!(providers.contains(&"crossref"));
    assert_eq!(merged["in_project"], false);
    assert!(merged["source_id"].is_null());
}

#[tokio::test]
async fn mailto_is_only_sent_when_a_contact_email_is_configured() {
    let app = build(None).await;
    let (openalex, crossref, semantic_scholar) = start_empty_providers().await;

    let router = with_literature_override(
        &app,
        LiteratureBaseUrls {
            openalex: openalex.uri(),
            crossref: crossref.uri(),
            semantic_scholar: semantic_scholar.uri(),
            unpaywall: "http://127.0.0.1:1".to_string(),
        },
    );

    router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/literature/search",
            json!({ "query": "klima" }),
        ))
        .await
        .unwrap();

    let openalex_requests = openalex.received_requests().await.unwrap();
    assert!(!openalex_requests[0]
        .url
        .query()
        .unwrap_or("")
        .contains("mailto"));

    settings::set(
        &app.state.pool,
        "literature.contact_email",
        &json!("kontakt@example.org"),
    )
    .await
    .unwrap();

    router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/literature/search",
            json!({ "query": "klima" }),
        ))
        .await
        .unwrap();

    let openalex_requests = openalex.received_requests().await.unwrap();
    let last = openalex_requests.last().unwrap();
    assert!(last
        .url
        .query()
        .unwrap_or("")
        .contains("mailto=kontakt%40example.org"));
}

#[tokio::test]
async fn import_without_pdf_creates_a_ready_reference_only_source() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/literature/import"),
            json!({
                "record": {
                    "title": "Ein Referenzbeleg",
                    "authors": [{"family": "Doe", "given": "Jane"}],
                    "year": 2022,
                    "doi": "10.9/ref",
                    "abstract_text": "Dies ist ein Abstract."
                },
                "fetch_pdf": false
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = body_json(resp).await;
    assert_eq!(body["kind"], "web");
    assert_eq!(body["status"], "ready");
    assert_eq!(body["doi"], "10.9/ref");
    assert_eq!(body["chunk_count"], 1);
    let source_id = body["id"].as_str().unwrap().to_string();

    let chunks_resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/sources/{source_id}/chunks")))
        .await
        .unwrap();
    let chunks = body_json(chunks_resp).await;
    assert_eq!(chunks[0]["text"], "Dies ist ein Abstract.");
}

#[tokio::test]
async fn importing_the_same_doi_twice_returns_the_same_source() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let record = json!({
        "record": { "title": "Doppelter Import", "doi": "10.9/dup" },
        "fetch_pdf": false
    });

    let first = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/literature/import"),
            record.clone(),
        ))
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::CREATED);
    let first_id = body_json(first).await["id"].as_str().unwrap().to_string();

    let second = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/literature/import"),
            record,
        ))
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::OK);
    let second_id = body_json(second).await["id"].as_str().unwrap().to_string();
    assert_eq!(first_id, second_id);
}

/// Exercises the PDF import path directly through
/// `import_record_with_options`, the same seam `web_test.rs` uses for
/// `save_web_source`: the production API/tool always go through
/// `import_record`, which keeps the real SSRF guard, but a wiremock
/// server only ever listens on loopback, so a test needs `allow_private`
/// to reach it at all.
#[tokio::test]
async fn import_with_an_open_access_pdf_creates_a_ready_pdf_source_with_chunks() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let pdf_bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../eval/pdfs/stadtklima.pdf"
    ))
    .expect("read fixture pdf");

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/paper.pdf"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(pdf_bytes)
                .insert_header("content-type", "application/pdf"),
        )
        .mount(&server)
        .await;

    let record = tekmeris_core::literature::LitRecord {
        title: "Stadtklima Fixture".to_string(),
        doi: Some("10.9/stadtklima-pdf".to_string()),
        oa_pdf_url: Some(format!("{}/paper.pdf", server.uri())),
        ..Default::default()
    };

    let opts = FetchOptions {
        allow_private: true,
        ..Default::default()
    };
    let source =
        literature::import_record_with_options(&app.state, &project_id, &record, true, &opts)
            .await
            .expect("import with pdf should succeed");
    assert_eq!(source.kind, "pdf");

    for _ in 0..200 {
        let current = tekmeris_core::db::sources::get(&app.state.pool, &source.id)
            .await
            .unwrap();
        if current.status == "ready" {
            let chunks =
                tekmeris_core::db::sources::list_chunks(&app.state.pool, &source.id, 0, 10)
                    .await
                    .unwrap();
            assert!(!chunks.is_empty());
            assert!(chunks[0].page_from.is_some());
            return;
        }
        if current.status == "failed" {
            panic!("pdf import failed: {:?}", current.error);
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("pdf source never reached ready status");
}

#[tokio::test]
async fn literature_search_tool_returns_numbered_hits() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let openalex = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "title": "Ein Fund",
                "doi": "10.1/fund",
                "publication_year": 2023,
                "type": "article"
            }]
        })))
        .mount(&openalex)
        .await;
    let crossref = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(empty_crossref_body()))
        .mount(&crossref)
        .await;
    let semantic_scholar = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/graph/v1/paper/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(empty_semantic_scholar_body()))
        .mount(&semantic_scholar)
        .await;

    let mut state = app.state.clone();
    state.literature_override = Some(LiteratureBaseUrls {
        openalex: openalex.uri(),
        crossref: crossref.uri(),
        semantic_scholar: semantic_scholar.uri(),
        unpaywall: "http://127.0.0.1:1".to_string(),
    });

    let tool = state.tools.clone().get("literature_search").unwrap();
    let citations = tokio::sync::Mutex::new(CitationRegistry::new());
    let ctx = ToolContext {
        state: &state,
        project_id: &project_id,
        chat_id: "chat-1",
        citations: &citations,
    };
    let output = tool.call(&ctx, json!({ "query": "fund" })).await.unwrap();
    assert!(output.content.contains("1. "));
    assert!(output.content.contains("Ein Fund"));
    assert!(output.content.contains("nicht zitierfähig"));
}
