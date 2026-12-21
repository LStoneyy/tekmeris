use crate::common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use common::{body_json, body_text, build, TestApp};
use tekmeris_core::db::settings;
use tekmeris_core::literature::LiteratureBaseUrls;
use tekmeris_core::llm::{ChatResponse, StreamEvent};
use tekmeris_core::web::FetchOptions;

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

/// Splits a collected `text/event-stream` body into `(event_name, data_json)`
/// pairs in the order they appeared. Same approach as `chat_sse_test.rs`.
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

/// A fresh router built from a cloned state with the literature base
/// URLs pointed at mock servers and the recipe's own PDF fetch allowed
/// to reach them, the same test seam `literature_test.rs` uses for the
/// literature import route plus the recipe-only `recipe_fetch_override`
/// (not a production input - see `AppState::recipe_fetch_override`).
fn with_recipe_overrides(app: &TestApp, base_urls: LiteratureBaseUrls) -> axum::Router {
    let mut state = app.state.clone();
    state.literature_override = Some(base_urls);
    state.recipe_fetch_override = Some(FetchOptions {
        allow_private: true,
        ..Default::default()
    });
    tekmeris_core::api::router(state)
}

async fn setup_project_with_model(app: &TestApp) -> (String, String, String) {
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
            json!({ "name": "p", "mode": "research", "main_model_id": model_id }),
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

    (project_id, model_id, chat_id)
}

fn empty_crossref_body() -> serde_json::Value {
    json!({ "message": { "items": [] } })
}

/// Page 3 of `eval/pdfs/stadtklima.pdf` (see `eval/corpus/stadtklima.txt`)
/// is the one paragraph in the whole document that mentions a
/// `Höchsttemperatur` measured at the `Marktplatz`, overlooking a
/// `Wiesenfläche` at the `Stadtrand` during the `Abendfahrten` - words
/// that occur nowhere else in the fixture. Used as the recipe's topic so
/// the very first retrieval query (the topic itself) returns exactly
/// that page's chunk and nothing else, making it deterministically the
/// first (and only, for this test) citation label, `S1`.
const TOPIC: &str =
    "Höchsttemperatur am Marktplatz, Wiesenfläche am Stadtrand und die Abendfahrten in Lindenau";
const EXACT_QUOTE: &str = "Der heißeste Einzeltag der Messreihe war der 11. Juli mit einer Höchsttemperatur von 38,2 Grad Celsius an der Station auf dem Marktplatz";
const INVENTED_QUOTE: &str = "Die Innenstadt kühlte sich nie unter 30 Grad ab";

fn scripted_answer() -> String {
    format!(
        "## Ergebnisse\n\nIn Lindenau zeigte sich ein deutlicher städtischer Wärmeinseleffekt: \
         „{EXACT_QUOTE}“ [S1]. Außerdem wird berichtet: „{INVENTED_QUOTE}“ [S1]."
    )
}

async fn pdf_mock_server() -> MockServer {
    let server = MockServer::start().await;
    let bytes = std::fs::read("../../eval/pdfs/stadtklima.pdf").expect("stadtklima.pdf fixture");
    Mock::given(method("GET"))
        .and(path("/files/stadtklima.pdf"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(bytes)
                .insert_header("content-type", "application/pdf"),
        )
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn full_literature_review_flow_cites_imports_and_marks_an_invented_quote() {
    let app = build(None).await;
    let (project_id, _model_id, chat_id) = setup_project_with_model(&app).await;
    settings::set(&app.state.pool, "verification.enabled", &json!(false))
        .await
        .unwrap();

    let pdf_server = pdf_mock_server().await;

    let openalex = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "title": "Stadtklima und Gründächer in Lindenau",
                "doi": "https://doi.org/10.1/stadtklima",
                "publication_year": 2022,
                "type": "report",
                "authorships": [{"author": {"display_name": "Jane Doe"}}],
                "best_oa_location": { "pdf_url": format!("{}/files/stadtklima.pdf", pdf_server.uri()) }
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

    // Semantic Scholar is unreachable - this must surface as a provider
    // failure in the `search` step's detail, without failing the recipe.
    let semantic_scholar = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/graph/v1/paper/search"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&semantic_scholar)
        .await;

    let router = with_recipe_overrides(
        &app,
        LiteratureBaseUrls {
            openalex: openalex.uri(),
            crossref: crossref.uri(),
            semantic_scholar: semantic_scholar.uri(),
            unpaywall: "http://127.0.0.1:1".to_string(),
        },
    );

    app.mock.push_response(ChatResponse {
        content: r#"{"queries": ["Wärmeinsel Lindenau Gründach", "Gründach Kühlung Lindenau"]}"#
            .to_string(),
        ..Default::default()
    });
    app.mock.push_response(ChatResponse {
        content: r#"{"selected": [1], "reason": "einzige passende Quelle"}"#.to_string(),
        ..Default::default()
    });
    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta(scripted_answer())),
        Ok(StreamEvent::Done {
            finish_reason: Some("stop".into()),
            usage: None,
        }),
    ]);

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/literature_review"),
            json!({ "topic": TOPIC, "use_zotero": false }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.first(), Some(&"message_start"));
    assert_eq!(names.last(), Some(&"done"));
    assert!(names.contains(&"delta"));
    assert!(names.contains(&"citations"));
    assert!(
        !names.contains(&"verifying"),
        "verification was disabled for this test"
    );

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
    let expected_steps = [
        "plan_queries",
        "search",
        "select",
        "import",
        "retrieve",
        "write",
        "verify_quotes",
        "bibliography",
    ];
    for (expected_index, expected_id) in expected_steps.iter().enumerate() {
        let running = step_events
            .iter()
            .find(|(i, s, status)| *i == expected_index && s == expected_id && status == "running");
        let done = step_events
            .iter()
            .find(|(i, s, status)| *i == expected_index && s == expected_id && status == "done");
        assert!(running.is_some(), "missing running event for {expected_id}");
        assert!(done.is_some(), "missing done event for {expected_id}");
    }
    // The `search` step must report that Semantic Scholar failed.
    let search_done = step_events
        .iter()
        .find(|(i, _, status)| *i == 1 && status == "done")
        .unwrap();
    let search_detail = events
        .iter()
        .find(|(n, p)| n == "recipe_step" && p["index"] == 1 && p["status"] == "done")
        .map(|(_, p)| p["detail"].as_str().unwrap_or("").to_string())
        .unwrap_or_default();
    let _ = search_done;
    assert!(
        search_detail.contains("semantic_scholar"),
        "search step detail was: {search_detail}"
    );

    let (_, done_payload) = events.last().unwrap();
    let message = &done_payload["message"];
    let content = message["content"].as_str().unwrap();
    assert!(
        content.contains(&format!("„{EXACT_QUOTE}“")),
        "content was: {content}"
    );
    assert!(
        content.contains(&format!("{INVENTED_QUOTE} [sinngemäß]")),
        "content was: {content}"
    );
    assert!(
        !content.contains(&format!("„{INVENTED_QUOTE}")),
        "invented quote must lose its quotation marks: {content}"
    );
    assert!(content.contains("## Literatur"), "content was: {content}");
    assert!(content.contains("## Belege"), "content was: {content}");
    assert!(
        content.find("## Belege").unwrap() < content.find("## Literatur").unwrap(),
        "content was: {content}"
    );
    assert!(
        content.contains("- [S1]") && content.contains(", S. 3"),
        "Belege entry with page missing from: {content}"
    );
    assert!(
        content.contains("Doe") || content.contains("Lindenau"),
        "bibliography entry missing from: {content}"
    );

    let entries = message["citations"]["entries"].as_array().unwrap();
    // The recipe may retrieve more than one passage from the source (up
    // to three), but the scripted answer only ever cites the first one
    // it saw - the page-3 chunk, deterministically labelled `S1` (see
    // `TOPIC`'s doc comment).
    let used: Vec<&str> = message["citations"]["used"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(used, vec!["S1"]);
    let s1 = entries
        .iter()
        .find(|e| e["label"] == "S1")
        .expect("S1 registered");
    assert_eq!(s1["page_from"], 3);

    // The user message stored before the run is the topic prompt.
    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/chats/{chat_id}/messages")))
        .await
        .unwrap();
    let messages = body_json(resp).await;
    let messages = messages.as_array().unwrap();
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(
        messages[0]["content"],
        format!("Literaturrecherche: {TOPIC}")
    );
    assert_eq!(messages[1]["role"], "assistant");

    // The candidate was actually imported into the project.
    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/projects/{project_id}/sources")))
        .await
        .unwrap();
    let sources = body_json(resp).await;
    let sources = sources.as_array().unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0]["kind"], "pdf");
    assert_eq!(sources[0]["status"], "ready");
}

#[tokio::test]
async fn a_failed_pdf_import_is_refilled_from_the_next_relevant_candidate() {
    let app = build(None).await;
    let (project_id, _model_id, chat_id) = setup_project_with_model(&app).await;
    settings::set(&app.state.pool, "verification.enabled", &json!(false))
        .await
        .unwrap();

    let pdf_server = pdf_mock_server().await;
    // A second, "broken" download at the same mock server: looks like a
    // PDF link but isn't valid PDF bytes, so the import fails the same
    // way the real-world "die heruntergeladene Datei war kein PDF" case
    // does.
    Mock::given(method("GET"))
        .and(path("/files/broken.pdf"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(b"not a pdf".to_vec())
                .insert_header("content-type", "application/pdf"),
        )
        .mount(&pdf_server)
        .await;

    let openalex = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                {
                    "title": "Höchsttemperatur und Wärmeinsel in Lindenau, Teil 1",
                    "doi": "https://doi.org/10.1/broken",
                    "publication_year": 2021,
                    "type": "report",
                    "authorships": [{"author": {"display_name": "Erika Fehl"}}],
                    "best_oa_location": { "pdf_url": format!("{}/files/broken.pdf", pdf_server.uri()) }
                },
                {
                    "title": "Höchsttemperatur und Wärmeinsel in Lindenau, Teil 2",
                    "doi": "https://doi.org/10.1/stadtklima-refill",
                    "publication_year": 2022,
                    "type": "report",
                    "authorships": [{"author": {"display_name": "Jane Doe"}}],
                    "best_oa_location": { "pdf_url": format!("{}/files/stadtklima.pdf", pdf_server.uri()) }
                }
            ]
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
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [] })))
        .mount(&semantic_scholar)
        .await;

    let router = with_recipe_overrides(
        &app,
        LiteratureBaseUrls {
            openalex: openalex.uri(),
            crossref: crossref.uri(),
            semantic_scholar: semantic_scholar.uri(),
            unpaywall: "http://127.0.0.1:1".to_string(),
        },
    );

    app.mock.push_response(ChatResponse {
        content: r#"{"queries": ["Wärmeinsel Lindenau"]}"#.to_string(),
        ..Default::default()
    });
    // Only the first (broken) candidate is selected by the model; the
    // second one must come in through the refill, not the selection.
    app.mock.push_response(ChatResponse {
        content: r#"{"selected": [1], "reason": "einzige passende Quelle"}"#.to_string(),
        ..Default::default()
    });
    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta("Kein Zitat hier.".to_string())),
        Ok(StreamEvent::Done {
            finish_reason: Some("stop".into()),
            usage: None,
        }),
    ]);

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/literature_review"),
            json!({ "topic": TOPIC, "use_zotero": false }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.last(), Some(&"done"));

    let import_detail = events
        .iter()
        .find(|(n, p)| n == "recipe_step" && p["index"] == 3 && p["status"] == "done")
        .map(|(_, p)| p["detail"].as_str().unwrap_or("").to_string())
        .unwrap_or_default();
    assert!(
        import_detail.contains("nachgefüllt"),
        "import step detail was: {import_detail}"
    );
    assert!(
        import_detail.contains("fehlgeschlagen"),
        "import step detail was: {import_detail}"
    );

    // The broken candidate never produced a usable source; the refilled
    // replacement did.
    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/projects/{project_id}/sources")))
        .await
        .unwrap();
    let sources = body_json(resp).await;
    let sources = sources.as_array().unwrap();
    assert_eq!(sources.len(), 1, "sources were: {sources:?}");
    assert_eq!(sources[0]["kind"], "pdf");
    assert_eq!(sources[0]["status"], "ready");
    assert_eq!(
        sources[0]["title"],
        "Höchsttemperatur und Wärmeinsel in Lindenau, Teil 2"
    );
}

#[tokio::test]
async fn a_second_recipe_request_while_one_is_running_is_rejected_with_409() {
    let app = build(None).await;
    let (_project_id, _model_id, chat_id) = setup_project_with_model(&app).await;

    let openalex = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "results": [] }))
                .set_delay(Duration::from_millis(300)),
        )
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
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [] })))
        .mount(&semantic_scholar)
        .await;

    let router = with_recipe_overrides(
        &app,
        LiteratureBaseUrls {
            openalex: openalex.uri(),
            crossref: crossref.uri(),
            semantic_scholar: semantic_scholar.uri(),
            unpaywall: "http://127.0.0.1:1".to_string(),
        },
    );

    app.mock.push_response(ChatResponse {
        content: r#"{"queries": ["a", "b"]}"#.to_string(),
        ..Default::default()
    });

    let router_for_task = router.clone();
    let chat_id_for_task = chat_id.clone();
    let request_task = tokio::spawn(async move {
        router_for_task
            .oneshot(json_request(
                "POST",
                &format!("/api/chats/{chat_id_for_task}/recipes/literature_review"),
                json!({ "topic": "irgendein Thema", "use_zotero": false }),
            ))
            .await
            .unwrap()
    });

    tokio::time::sleep(Duration::from_millis(60)).await;

    let second = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/literature_review"),
            json!({ "topic": "ein anderes Thema", "use_zotero": false }),
        ))
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::CONFLICT);
    let body = body_json(second).await;
    assert_eq!(body["error"]["code"], "turn_in_progress");

    let first_resp = request_task.await.unwrap();
    let _ = body_text(first_resp).await;
}

#[tokio::test]
async fn no_candidates_at_all_ends_in_a_normal_answer_not_an_error() {
    let app = build(None).await;
    let (_project_id, _model_id, chat_id) = setup_project_with_model(&app).await;

    let openalex = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [] })))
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
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [] })))
        .mount(&semantic_scholar)
        .await;

    let router = with_recipe_overrides(
        &app,
        LiteratureBaseUrls {
            openalex: openalex.uri(),
            crossref: crossref.uri(),
            semantic_scholar: semantic_scholar.uri(),
            unpaywall: "http://127.0.0.1:1".to_string(),
        },
    );

    app.mock.push_response(ChatResponse {
        content: r#"{"queries": ["etwas", "noch etwas"]}"#.to_string(),
        ..Default::default()
    });

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/literature_review"),
            json!({ "topic": "ein Thema ohne jeden Treffer", "use_zotero": false }),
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
    assert!(content.contains("keine passenden Quellen"), "{content}");

    let skipped: Vec<&str> = events
        .iter()
        .filter(|(n, p)| n == "recipe_step" && p["status"] == "skipped")
        .map(|(_, p)| p["step"].as_str().unwrap())
        .collect();
    assert_eq!(
        skipped,
        vec![
            "select",
            "import",
            "retrieve",
            "write",
            "verify_quotes",
            "bibliography",
        ]
    );
}

#[tokio::test]
async fn a_transport_error_in_the_plan_step_aborts_with_model_unreachable() {
    let app = build(None).await;
    let (project_id, _model_id, chat_id) = setup_project_with_model(&app).await;

    let openalex = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [] })))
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
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [] })))
        .mount(&semantic_scholar)
        .await;

    let router = with_recipe_overrides(
        &app,
        LiteratureBaseUrls {
            openalex: openalex.uri(),
            crossref: crossref.uri(),
            semantic_scholar: semantic_scholar.uri(),
            unpaywall: "http://127.0.0.1:1".to_string(),
        },
    );

    // The very first model call (the `plan_queries` step) fails at the
    // transport level, not with a bad JSON reply.
    app.mock
        .push_response_error(tekmeris_core::llm::LlmError::Timeout);

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/literature_review"),
            json!({ "topic": "irgendein Thema", "use_zotero": false }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.last(), Some(&"error"));
    assert!(!names.contains(&"done"));

    let (_, error_payload) = events.last().unwrap();
    let message = error_payload["message"].as_str().unwrap();
    assert!(
        message.starts_with("Das Modell ist nicht erreichbar."),
        "message was: {message}"
    );

    let plan_step = events
        .iter()
        .find(|(n, p)| n == "recipe_step" && p["index"] == 0 && p["status"] == "failed")
        .expect("plan_queries step must be reported as failed");
    let _ = plan_step;

    // Nothing was imported: the recipe aborted before the `search`/
    // `select`/`import` steps ever ran.
    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/projects/{project_id}/sources")))
        .await
        .unwrap();
    let sources = body_json(resp).await;
    assert_eq!(sources.as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn an_off_topic_hit_is_not_imported_even_when_the_model_selection_is_invalid() {
    let app = build(None).await;
    let (project_id, _model_id, chat_id) = setup_project_with_model(&app).await;
    settings::set(&app.state.pool, "verification.enabled", &json!(false))
        .await
        .unwrap();

    let openalex = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                {
                    "title": "Wärmeinsel-Effekt in Lindenau",
                    "doi": "https://doi.org/10.1/on-topic",
                    "publication_year": 2021,
                    "type": "report",
                    "authorships": [{"author": {"display_name": "Jane Doe"}}],
                    "abstract_inverted_index": { "Wärmeinsel": [0], "Lindenau": [1] }
                },
                {
                    "title": "Softwaretests in der Industrie",
                    "doi": "https://doi.org/10.1/off-topic",
                    "publication_year": 2021,
                    "type": "report",
                    "authorships": [{"author": {"display_name": "John Roe"}}],
                    "abstract_inverted_index": { "Softwaretests": [0], "Industrie": [1] }
                }
            ]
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
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [] })))
        .mount(&semantic_scholar)
        .await;

    let router = with_recipe_overrides(
        &app,
        LiteratureBaseUrls {
            openalex: openalex.uri(),
            crossref: crossref.uri(),
            semantic_scholar: semantic_scholar.uri(),
            unpaywall: "http://127.0.0.1:1".to_string(),
        },
    );

    app.mock.push_response(ChatResponse {
        content: r#"{"queries": ["Wärmeinsel Lindenau"]}"#.to_string(),
        ..Default::default()
    });
    // The select step's reply is invalid JSON, so the recipe falls back
    // to "take the top of the (already filtered) list" - which must
    // only ever contain the on-topic candidate by this point.
    app.mock.push_response(ChatResponse {
        content: "das ist kein JSON".to_string(),
        ..Default::default()
    });
    app.mock.push_stream(vec![
        Ok(StreamEvent::ContentDelta("Kein Zitat hier.".to_string())),
        Ok(StreamEvent::Done {
            finish_reason: Some("stop".into()),
            usage: None,
        }),
    ]);

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/literature_review"),
            json!({ "topic": "Wärmeinsel-Effekt in Lindenau", "use_zotero": false }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.last(), Some(&"done"));

    let search_detail = events
        .iter()
        .find(|(n, p)| n == "recipe_step" && p["index"] == 1 && p["status"] == "done")
        .map(|(_, p)| p["detail"].as_str().unwrap_or("").to_string())
        .unwrap_or_default();
    assert!(
        search_detail.contains("1 themenfremde"),
        "search step detail was: {search_detail}"
    );

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/projects/{project_id}/sources")))
        .await
        .unwrap();
    let sources = body_json(resp).await;
    let sources = sources.as_array().unwrap();
    assert_eq!(sources.len(), 1, "only the on-topic candidate: {sources:?}");
    assert_eq!(sources[0]["title"], "Wärmeinsel-Effekt in Lindenau");
}

#[tokio::test]
async fn a_stream_error_in_the_write_step_ends_the_run_with_an_error_event() {
    let app = build(None).await;
    let (_project_id, _model_id, chat_id) = setup_project_with_model(&app).await;
    settings::set(&app.state.pool, "verification.enabled", &json!(false))
        .await
        .unwrap();

    let pdf_server = pdf_mock_server().await;
    let openalex = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "title": "Stadtklima und Gründächer in Lindenau",
                "doi": "https://doi.org/10.1/stadtklima-error",
                "publication_year": 2022,
                "type": "report",
                "authorships": [{"author": {"display_name": "Jane Doe"}}],
                "best_oa_location": { "pdf_url": format!("{}/files/stadtklima.pdf", pdf_server.uri()) }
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
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [] })))
        .mount(&semantic_scholar)
        .await;

    let router = with_recipe_overrides(
        &app,
        LiteratureBaseUrls {
            openalex: openalex.uri(),
            crossref: crossref.uri(),
            semantic_scholar: semantic_scholar.uri(),
            unpaywall: "http://127.0.0.1:1".to_string(),
        },
    );

    app.mock.push_response(ChatResponse {
        content: r#"{"queries": ["a", "b"]}"#.to_string(),
        ..Default::default()
    });
    app.mock.push_response(ChatResponse {
        content: r#"{"selected": [1], "reason": "ok"}"#.to_string(),
        ..Default::default()
    });
    app.mock
        .push_stream(vec![Err(tekmeris_core::llm::LlmError::Other(
            "Verbindung abgebrochen".to_string(),
        ))]);

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/chats/{chat_id}/recipes/literature_review"),
            json!({ "topic": TOPIC, "use_zotero": false }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let text = body_text(resp).await;
    let events = parse_sse(&text);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.last(), Some(&"error"));
    assert!(!names.contains(&"done"));

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/chats/{chat_id}/messages")))
        .await
        .unwrap();
    let messages = body_json(resp).await;
    let messages = messages.as_array().unwrap();
    // Only the user message was stored; the failed write never produced
    // an assistant message to persist.
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
}
