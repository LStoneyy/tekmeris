use crate::common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;
use wiremock::matchers::{header as header_matcher, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use common::{body_json, build, TestApp};
use tekmeris_core::zotero::{self, LocalZotero, WebZotero, ZoteroClient, ZoteroError};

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
            json!({ "name": "Zotero Test Project" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await["id"].as_str().unwrap().to_string()
}

/// Same pattern as `literature_test.rs`'s `with_literature_override`: a
/// fresh router built from a cloned state with the Zotero client
/// replaced by a test double, so the API routes exercise exactly the
/// same code path as production, just pointed at a mock server.
fn with_zotero_override(app: &TestApp, client: Arc<dyn ZoteroClient>) -> axum::Router {
    let mut state = app.state.clone();
    state.zotero_override = Some(client);
    tekmeris_core::api::router(state)
}

fn article_json(key: &str) -> serde_json::Value {
    json!([{
        "key": key,
        "data": {
            "itemType": "journalArticle",
            "title": "Das Gedächtnis der Stadt",
            "creators": [{"firstName": "Anna", "lastName": "Müller", "creatorType": "author"}],
            "date": "2019-03-05",
            "DOI": "10.1234/gedaechtnis",
            "publicationTitle": "Zeitschrift für Erinnerung",
            "abstractNote": "Ein Abstract über Erinnerungskultur."
        }
    }])
}

fn book_json(key: &str) -> serde_json::Value {
    json!([{
        "key": key,
        "data": {
            "itemType": "book",
            "title": "Grundlagen der Erinnerungskultur",
            "creators": [{"firstName": "Jonas", "lastName": "Schmidt", "creatorType": "author"}],
            "date": "2015",
            "abstractNote": "Ein Lehrbuch."
        }
    }])
}

fn pdf_attachment_json(att_key: &str) -> serde_json::Value {
    json!([{
        "key": att_key,
        "data": {
            "itemType": "attachment",
            "contentType": "application/pdf"
        }
    }])
}

// --- Web client ------------------------------------------------------

#[tokio::test]
async fn web_client_sends_api_key_and_version_headers() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/42/items"))
        .and(header_matcher("Zotero-API-Key", "secret-key"))
        .and(header_matcher("Zotero-API-Version", "3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(article_json("ABCD1234")))
        .mount(&server)
        .await;

    let client = WebZotero::new(server.uri(), "42", "secret-key");
    let items = client
        .search("Gedächtnis", 5)
        .await
        .expect("search should succeed");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].key, "ABCD1234");
}

#[tokio::test]
async fn web_client_maps_403_to_unauthorized() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/42/items"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;

    let client = WebZotero::new(server.uri(), "42", "wrong-key");
    let err = client.search("x", 5).await.unwrap_err();
    assert!(matches!(err, ZoteroError::Unauthorized));
}

// --- Local client: search, children, PDF ------------------------------

#[tokio::test]
async fn local_client_search_resolves_items() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items"))
        .respond_with(ResponseTemplate::new(200).set_body_json(article_json("ABCD1234")))
        .mount(&server)
        .await;

    let client = LocalZotero::new(server.uri());
    let items = client
        .search("Gedächtnis", 5)
        .await
        .expect("search should succeed");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "Das Gedächtnis der Stadt");
    // Better BibTeX isn't mounted, so the citekey stays unset instead of failing the search.
    assert!(items[0].citekey.is_none());
}

#[tokio::test]
async fn local_client_get_item_finds_the_pdf_child() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/ABCD1234"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": "ABCD1234",
            "data": article_json("ABCD1234")[0]["data"]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/ABCD1234/children"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pdf_attachment_json("ATT1")))
        .mount(&server)
        .await;

    let client = LocalZotero::new(server.uri());
    let item = client
        .get_item("ABCD1234")
        .await
        .expect("get_item should succeed");
    assert_eq!(item.pdf_attachment_key.as_deref(), Some("ATT1"));
}

// --- Import ------------------------------------------------------------

async fn mount_item_with_pdf(server: &MockServer, key: &str, att_key: &str, pdf_bytes: Vec<u8>) {
    Mock::given(method("GET"))
        .and(path(format!("/api/users/0/items/{key}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": key,
            "data": article_json(key)[0]["data"]
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/api/users/0/items/{key}/children")))
        .respond_with(ResponseTemplate::new(200).set_body_json(pdf_attachment_json(att_key)))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/api/users/0/items/{att_key}/file")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(pdf_bytes)
                .insert_header("content-type", "application/pdf"),
        )
        .mount(server)
        .await;
}

#[tokio::test]
async fn importing_an_item_with_a_pdf_creates_a_ready_pdf_source() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let pdf_bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../eval/pdfs/gedaechtnis.pdf"
    ))
    .expect("read fixture pdf");

    let server = MockServer::start().await;
    mount_item_with_pdf(&server, "ABCD1234", "ATT1", pdf_bytes).await;

    let client: Arc<dyn ZoteroClient> = Arc::new(LocalZotero::new(server.uri()));
    let outcomes = zotero::import_items(
        &app.state,
        client.as_ref(),
        &project_id,
        &["ABCD1234".to_string()],
        true,
    )
    .await;

    assert_eq!(outcomes.len(), 1);
    let source = outcomes[0].source.clone().expect("import should succeed");
    assert_eq!(source.kind, "pdf");
    assert_eq!(source.zotero_key.as_deref(), Some("ABCD1234"));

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
            return;
        }
        if current.status == "failed" {
            panic!("zotero pdf import failed: {:?}", current.error);
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("zotero pdf import never finished");
}

#[tokio::test]
async fn importing_an_item_without_an_attachment_creates_a_reference_only_source() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/BOOK0001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": "BOOK0001",
            "data": book_json("BOOK0001")[0]["data"]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/BOOK0001/children"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    let client: Arc<dyn ZoteroClient> = Arc::new(LocalZotero::new(server.uri()));
    let outcomes = zotero::import_items(
        &app.state,
        client.as_ref(),
        &project_id,
        &["BOOK0001".to_string()],
        true,
    )
    .await;

    let source = outcomes[0].source.clone().expect("import should succeed");
    assert_eq!(source.kind, "zotero");
    assert_eq!(source.status, "ready");
    assert_eq!(source.zotero_key.as_deref(), Some("BOOK0001"));
}

#[tokio::test]
async fn importing_the_same_key_twice_does_not_duplicate() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/BOOK0001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": "BOOK0001",
            "data": book_json("BOOK0001")[0]["data"]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/BOOK0001/children"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    let client: Arc<dyn ZoteroClient> = Arc::new(LocalZotero::new(server.uri()));

    let first = zotero::import_items(
        &app.state,
        client.as_ref(),
        &project_id,
        &["BOOK0001".to_string()],
        true,
    )
    .await;
    let first_id = first[0].source.clone().unwrap().id;

    let second = zotero::import_items(
        &app.state,
        client.as_ref(),
        &project_id,
        &["BOOK0001".to_string()],
        true,
    )
    .await;
    let second_id = second[0].source.clone().unwrap().id;

    assert_eq!(first_id, second_id);
}

#[tokio::test]
async fn one_failing_import_does_not_abort_the_others() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/BOOK0001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": "BOOK0001",
            "data": book_json("BOOK0001")[0]["data"]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/BOOK0001/children"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/MISSING1"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let client: Arc<dyn ZoteroClient> = Arc::new(LocalZotero::new(server.uri()));
    let outcomes = zotero::import_items(
        &app.state,
        client.as_ref(),
        &project_id,
        &["MISSING1".to_string(), "BOOK0001".to_string()],
        true,
    )
    .await;

    assert_eq!(outcomes.len(), 2);
    assert!(outcomes[0].source.is_none());
    assert!(outcomes[0].error.is_some());
    assert!(outcomes[1].source.is_some());
}

// --- API routes ----------------------------------------------------

#[tokio::test]
async fn status_reports_not_reachable_with_the_german_hint_when_nothing_listens() {
    let app = build(None).await;
    app.router
        .clone()
        .oneshot(json_request(
            "PUT",
            "/api/settings/zotero.mode",
            json!("local"),
        ))
        .await
        .unwrap();
    app.router
        .clone()
        .oneshot(json_request(
            "PUT",
            "/api/settings/zotero.local_url",
            json!("http://127.0.0.1:1"),
        ))
        .await
        .unwrap();

    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/zotero/status"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["mode"], "local");
    assert_eq!(body["reachable"], false);
    assert!(body["message"].as_str().unwrap().contains("Zotero"));
}

#[tokio::test]
async fn search_with_mode_none_answers_with_a_conflict_envelope() {
    let app = build(None).await;
    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/zotero/search?q=test"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body = body_json(resp).await;
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("nicht konfiguriert"));
}

#[tokio::test]
async fn search_route_flags_items_already_in_the_project() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items"))
        .respond_with(ResponseTemplate::new(200).set_body_json(article_json("ABCD1234")))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/ABCD1234"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": "ABCD1234",
            "data": article_json("ABCD1234")[0]["data"]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/ABCD1234/children"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    let client: Arc<dyn ZoteroClient> = Arc::new(LocalZotero::new(server.uri()));
    let router = with_zotero_override(&app, client.clone());

    let resp = router
        .clone()
        .oneshot(get_request(&format!(
            "/api/zotero/search?q=Gedaechtnis&project_id={project_id}"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["items"][0]["in_project"], false);

    zotero::import_items(
        &app.state,
        client.as_ref(),
        &project_id,
        &["ABCD1234".to_string()],
        false,
    )
    .await;

    let resp = router
        .clone()
        .oneshot(get_request(&format!(
            "/api/zotero/search?q=Gedaechtnis&project_id={project_id}"
        )))
        .await
        .unwrap();
    let body = body_json(resp).await;
    assert_eq!(body["items"][0]["in_project"], true);
}

#[tokio::test]
async fn import_route_creates_a_source_and_returns_it() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/BOOK0001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": "BOOK0001",
            "data": book_json("BOOK0001")[0]["data"]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/users/0/items/BOOK0001/children"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    let client: Arc<dyn ZoteroClient> = Arc::new(LocalZotero::new(server.uri()));
    let router = with_zotero_override(&app, client);

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/zotero/import"),
            json!({ "keys": ["BOOK0001"], "with_pdf": true }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["results"][0]["key"], "BOOK0001");
    assert_eq!(body["results"][0]["source"]["kind"], "zotero");
    assert_eq!(body["results"][0]["source"]["zotero_key"], "BOOK0001");
}
