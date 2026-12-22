use crate::common;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use serde_json::json;
use tower::ServiceExt;

use common::{body_bytes, body_json, body_text, build, FakeLatexEngine, FakeOfficeEngine, TestApp};
use tekmeris_core::docs::latex::LatexEngine;
use tekmeris_core::docs::office::OfficeEngine;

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

async fn create_project(app: &TestApp) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/projects",
            json!({ "name": "Dokumentenprojekt" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await["id"].as_str().unwrap().to_string()
}

const VALID_SOURCE: &str = "= Überschrift\nEin kurzer Absatz.";

#[tokio::test]
async fn create_asset_renders_a_first_ready_version() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "typst", "title": "Bericht", "source": VALID_SOURCE }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = body_json(resp).await;
    assert_eq!(body["asset"]["title"], "Bericht");
    assert_eq!(body["asset"]["current_version"], 1);
    assert_eq!(body["asset"]["status"], "ready");
    assert_eq!(body["versions"].as_array().unwrap().len(), 1);
    assert_eq!(body["versions"][0]["version"], 1);
    assert_eq!(body["versions"][0]["status"], "ready");
    assert!(body["versions"][0]["has_output"].as_bool().unwrap());
    assert_eq!(body["versions"][0]["preview_count"], 1);
}

#[tokio::test]
async fn creating_an_unsupported_kind_is_rejected() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "pptx", "title": "Bericht", "source": "..." }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body = body_json(resp).await;
    assert_eq!(
        body["error"]["message"],
        "Dieses Format wird noch nicht unterstützt."
    );
}

#[tokio::test]
async fn list_for_project_reports_the_current_versions_status() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    app.router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "typst", "title": "Bericht", "source": VALID_SOURCE }),
        ))
        .await
        .unwrap();

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/projects/{project_id}/assets")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    let list = body.as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["title"], "Bericht");
    assert_eq!(list[0]["status"], "ready");
}

#[tokio::test]
async fn adding_a_version_increments_it_and_keeps_the_previous_one() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "typst", "title": "Bericht", "source": VALID_SOURCE }),
        ))
        .await
        .unwrap();
    let asset_id = body_json(resp).await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/assets/{asset_id}/versions"),
            json!({ "source": "= Zweite Fassung\nAnderer Text.", "note": "Korrektur" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let version = body_json(resp).await;
    assert_eq!(version["version"], 2);
    assert_eq!(version["status"], "ready");
    assert_eq!(version["note"], "Korrektur");

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/assets/{asset_id}")))
        .await
        .unwrap();
    let body = body_json(resp).await;
    assert_eq!(body["asset"]["current_version"], 2);
    assert_eq!(body["versions"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_failed_render_keeps_the_source_and_reports_the_error() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "typst", "title": "Kaputt", "source": "#let x = (" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = body_json(resp).await;
    assert_eq!(body["asset"]["status"], "failed");
    let version = &body["versions"][0];
    assert_eq!(version["status"], "failed");
    let error = version["error"].as_str().unwrap();
    assert!(error.starts_with("Typst-Fehler:"));
    let asset_id = body["asset"]["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/assets/{asset_id}/versions/1/source"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let source = String::from_utf8(body_bytes(resp).await.to_vec()).unwrap();
    assert_eq!(source, "#let x = (");
}

#[tokio::test]
async fn output_and_preview_are_served_with_the_right_headers() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "typst", "title": "Bericht", "source": VALID_SOURCE }),
        ))
        .await
        .unwrap();
    let asset_id = body_json(resp).await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/assets/{asset_id}/versions/1/output"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/pdf"
    );
    let pdf = body_bytes(resp).await;
    assert!(pdf.starts_with(b"%PDF"));

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/assets/{asset_id}/versions/1/preview/1"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/svg+xml"
    );
    assert_eq!(
        resp.headers().get(header::CONTENT_SECURITY_POLICY).unwrap(),
        "default-src 'none'; style-src 'unsafe-inline'; img-src data:"
    );
    assert_eq!(
        resp.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    let svg = body_bytes(resp).await;
    assert!(svg.starts_with(b"<svg") || svg.windows(4).any(|w| w == b"<svg"));
}

#[tokio::test]
async fn deleting_an_asset_removes_its_files() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "typst", "title": "Bericht", "source": VALID_SOURCE }),
        ))
        .await
        .unwrap();
    let body = body_json(resp).await;
    let asset_id = body["asset"]["id"].as_str().unwrap().to_string();

    let asset_dir = app
        .state
        .files_dir
        .join(&project_id)
        .join("assets")
        .join(&asset_id);
    assert!(asset_dir.exists());

    let resp = app
        .router
        .clone()
        .oneshot(delete_request(&format!("/api/assets/{asset_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    assert!(!asset_dir.exists());

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/assets/{asset_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_unknown_asset_id_is_a_404_everywhere() {
    let app = build(None).await;

    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/assets/does-not-exist"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/assets/does-not-exist/versions/1/output"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    let resp = app
        .router
        .clone()
        .oneshot(delete_request("/api/assets/does-not-exist"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn renaming_an_asset_updates_its_title() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "typst", "title": "Alter Titel", "source": VALID_SOURCE }),
        ))
        .await
        .unwrap();
    let asset_id = body_json(resp).await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/assets/{asset_id}"),
            json!({ "title": "Neuer Titel" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_json(resp).await["title"], "Neuer Titel");
}

// --- LaTeX ---------------------------------------------------------------

const VALID_LATEX_SOURCE: &str =
    "\\documentclass{article}\n\\begin{document}\nHallo Welt.\n\\end{document}\n";

/// Same pattern as `with_literature_override` in `literature_test.rs`: a
/// fresh router built from a cloned state with the LaTeX engine swapped
/// out for a test double.
fn with_latex_engine(app: &TestApp, engine: Arc<dyn LatexEngine>) -> Router {
    let mut state = app.state.clone();
    state.latex = engine;
    tekmeris_core::api::router(state)
}

/// Same idea as `with_latex_engine`, for the Office engine.
fn with_office_engine(app: &TestApp, engine: Arc<dyn OfficeEngine>) -> Router {
    let mut state = app.state.clone();
    state.office = engine;
    tekmeris_core::api::router(state)
}

/// Polls `/api/assets/{id}` until its current version leaves `rendering`
/// (LaTeX renders in the background) or gives up after a couple of
/// seconds, so a stuck test fails loudly instead of hanging forever.
async fn wait_until_rendered(router: &Router, asset_id: &str) -> serde_json::Value {
    for _ in 0..200 {
        let resp = router
            .clone()
            .oneshot(get_request(&format!("/api/assets/{asset_id}")))
            .await
            .unwrap();
        let body = body_json(resp).await;
        if body["asset"]["status"] != "rendering" {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("asset {asset_id} never left status 'rendering'");
}

#[tokio::test]
async fn creating_a_latex_asset_renders_in_the_background_and_serves_the_pdf() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "latex", "title": "These", "source": VALID_LATEX_SOURCE }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = body_json(resp).await;
    // The HTTP call returns immediately, before the background compile
    // has had a chance to finish.
    assert_eq!(body["asset"]["status"], "rendering");
    assert_eq!(body["versions"][0]["status"], "rendering");
    let asset_id = body["asset"]["id"].as_str().unwrap().to_string();

    let detail = wait_until_rendered(&app.router, &asset_id).await;
    assert_eq!(detail["asset"]["status"], "ready");

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/assets/{asset_id}/versions/1/output"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let pdf = body_bytes(resp).await;
    assert!(pdf.starts_with(b"%PDF"));
}

#[tokio::test]
async fn a_failing_latex_engine_marks_the_version_failed_with_its_message() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let router = with_latex_engine(
        &app,
        Arc::new(FakeLatexEngine::failing("Undefined control sequence.")),
    );

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "latex", "title": "Kaputt", "source": VALID_LATEX_SOURCE }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let asset_id = body_json(resp).await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let detail = wait_until_rendered(&router, &asset_id).await;
    assert_eq!(detail["asset"]["status"], "failed");
    let error = detail["versions"][0]["error"].as_str().unwrap();
    assert!(error.starts_with("LaTeX-Fehler:"));
    assert!(error.contains("Undefined control sequence."));
}

#[tokio::test]
async fn a_missing_latex_engine_reports_that_latex_is_not_set_up() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let router = with_latex_engine(&app, Arc::new(FakeLatexEngine::missing()));

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "latex", "title": "Kaputt", "source": VALID_LATEX_SOURCE }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let asset_id = body_json(resp).await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let detail = wait_until_rendered(&router, &asset_id).await;
    assert_eq!(detail["asset"]["status"], "failed");
    assert_eq!(
        detail["versions"][0]["error"],
        "LaTeX ist nicht eingerichtet: Das Programm tectonic wurde nicht gefunden."
    );
}

#[tokio::test]
async fn adding_a_latex_version_to_an_existing_asset_also_renders_in_the_background() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "latex", "title": "These", "source": VALID_LATEX_SOURCE }),
        ))
        .await
        .unwrap();
    let asset_id = body_json(resp).await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    wait_until_rendered(&app.router, &asset_id).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/assets/{asset_id}/versions"),
            json!({ "source": VALID_LATEX_SOURCE, "note": "Korrektur" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let version = body_json(resp).await;
    assert_eq!(version["version"], 2);
    assert_eq!(version["status"], "rendering");

    let detail = wait_until_rendered(&app.router, &asset_id).await;
    assert_eq!(detail["asset"]["current_version"], 2);
    assert_eq!(detail["asset"]["status"], "ready");
}

/// Simulates a crashed/restarted process: a version left in `rendering`
/// (its background compile task is gone) must be swept to `failed` with
/// the German "interrupted" message - same idea as
/// `sources_test::fail_interrupted_sources_resets_stale_pending_and_processing_rows`,
/// `build_state` calls the equivalent for asset versions on every
/// startup.
#[tokio::test]
async fn fail_interrupted_versions_resets_stale_rendering_rows() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    // A compile that never finishes, standing in for one whose process
    // was killed mid-run: the version is left in `rendering` on purpose,
    // deterministically (unlike racing the near-instant `Ready` outcome).
    let router = with_latex_engine(&app, Arc::new(FakeLatexEngine::hanging()));

    let resp = router
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/assets"),
            json!({ "kind": "latex", "title": "These", "source": VALID_LATEX_SOURCE }),
        ))
        .await
        .unwrap();
    let asset_id = body_json(resp).await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let version = tekmeris_core::db::assets::get_version(&app.state.pool, &asset_id, 1)
        .await
        .unwrap();
    assert_eq!(version.status, "rendering");

    let affected = tekmeris_core::db::assets::fail_interrupted_versions(
        &app.state.pool,
        "Verarbeitung wurde unterbrochen. Bitte erneut versuchen.",
    )
    .await
    .unwrap();
    assert_eq!(affected, 1);

    let version = tekmeris_core::db::assets::get_version(&app.state.pool, &asset_id, 1)
        .await
        .unwrap();
    assert_eq!(version.status, "failed");
    assert_eq!(
        version.error.as_deref(),
        Some("Verarbeitung wurde unterbrochen. Bitte erneut versuchen.")
    );
}

#[tokio::test]
async fn docs_status_reports_latex_availability() {
    let app = build(None).await;

    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/docs/status"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_json(resp).await["latex_available"], true);

    let router = with_latex_engine(&app, Arc::new(FakeLatexEngine::missing()));
    let resp = router
        .oneshot(get_request("/api/docs/status"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_json(resp).await["latex_available"], false);
}

// --- slide decks (Beamer and Office pptx) --------------------------------

fn valid_outline() -> serde_json::Value {
    json!({
        "title": "Projektupdate",
        "subtitle": "Q4",
        "slides": [
            {
                "title": "Einleitung",
                "key_message": "Alles im Plan",
                "bullets": ["Punkt eins", "Punkt zwei"],
                "source_refs": ["S1"],
                "notes": "Betonen, dass alles im Plan ist."
            },
            {
                "title": "Ausblick",
                "bullets": ["Nächste Schritte"]
            }
        ]
    })
}

#[tokio::test]
async fn docs_status_reports_office_availability() {
    let app = build(None).await;

    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/docs/status"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["latex_available"], true);
    assert_eq!(body["office_available"], true);

    let router = with_office_engine(&app, Arc::new(FakeOfficeEngine::missing()));
    let resp = router
        .oneshot(get_request("/api/docs/status"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["latex_available"], true);
    assert_eq!(body["office_available"], false);
}

#[tokio::test]
async fn creating_a_pptx_deck_renders_in_the_background_and_serves_the_file() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/slides"),
            json!({ "format": "pptx", "outline": valid_outline() }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = body_json(resp).await;
    assert_eq!(body["asset"]["title"], "Projektupdate");
    // The stand-in program finishes within milliseconds, so the response
    // may already report the finished deck.
    let status = body["asset"]["status"].as_str().unwrap();
    assert!(
        status == "rendering" || status == "ready",
        "status was {status}"
    );
    let asset_id = body["asset"]["id"].as_str().unwrap().to_string();

    let detail = wait_until_rendered(&app.router, &asset_id).await;
    assert_eq!(detail["asset"]["status"], "ready");
    assert_eq!(detail["versions"][0]["preview_count"], 3); // title + 2 slides

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/assets/{asset_id}/versions/1/output"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    );
    let disposition = resp
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(disposition.starts_with("attachment;"));
    assert!(disposition.ends_with(".pptx\""));
    let file = body_bytes(resp).await;
    assert!(file.starts_with(b"PK"));

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/assets/{asset_id}/versions/1/preview/1"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/svg+xml"
    );
    assert_eq!(
        resp.headers().get(header::CONTENT_SECURITY_POLICY).unwrap(),
        "default-src 'none'; style-src 'unsafe-inline'; img-src data:"
    );
    assert_eq!(
        resp.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/assets/{asset_id}/versions/1/source"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/json"
    );
    let source: serde_json::Value = serde_json::from_slice(&body_bytes(resp).await).unwrap();
    assert_eq!(source["title"], "Projektupdate");
    assert_eq!(source["slides"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn creating_a_beamer_deck_is_a_latex_asset_whose_source_has_the_frames() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/slides"),
            json!({ "format": "beamer", "outline": valid_outline() }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = body_json(resp).await;
    assert_eq!(body["asset"]["title"], "Projektupdate");
    let asset_id = body["asset"]["id"].as_str().unwrap().to_string();

    let detail = wait_until_rendered(&app.router, &asset_id).await;
    assert_eq!(detail["asset"]["status"], "ready");

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/assets/{asset_id}/versions/1/source"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/plain; charset=utf-8"
    );
    let source = body_text(resp).await;
    assert!(source.contains("\\documentclass[aspectratio=169]{beamer}"));
    assert!(source.contains("\\begin{frame}{Einleitung}"));
    assert!(source.contains("\\begin{frame}{Ausblick}"));

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/assets/{asset_id}/versions/1/output"
        )))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/pdf"
    );
}

#[tokio::test]
async fn an_invalid_outline_is_rejected_with_a_german_message() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/slides"),
            json!({ "format": "pptx", "outline": { "title": "", "slides": [] } }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(resp).await["error"]["message"],
        "Titel darf nicht leer sein."
    );
}

#[tokio::test]
async fn a_failing_office_engine_marks_the_version_failed_with_its_message() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let router = with_office_engine(
        &app,
        Arc::new(FakeOfficeEngine::failing(
            "officecli batch ist fehlgeschlagen",
        )),
    );

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/slides"),
            json!({ "format": "pptx", "outline": valid_outline() }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let asset_id = body_json(resp).await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let detail = wait_until_rendered(&router, &asset_id).await;
    assert_eq!(detail["asset"]["status"], "failed");
    let error = detail["versions"][0]["error"].as_str().unwrap();
    assert!(error.starts_with("Office-Fehler:"));
    assert!(error.contains("officecli batch ist fehlgeschlagen"));
}

#[tokio::test]
async fn a_missing_office_engine_reports_that_office_is_not_set_up() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let router = with_office_engine(&app, Arc::new(FakeOfficeEngine::missing()));

    let resp = router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/slides"),
            json!({ "format": "pptx", "outline": valid_outline() }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let asset_id = body_json(resp).await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let detail = wait_until_rendered(&router, &asset_id).await;
    assert_eq!(detail["asset"]["status"], "failed");
    assert_eq!(
        detail["versions"][0]["error"],
        "Office-Dateien sind nicht eingerichtet: Das Programm officecli wurde nicht gefunden."
    );
}

#[tokio::test]
async fn adding_a_pptx_version_also_renders_in_the_background() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/slides"),
            json!({ "format": "pptx", "outline": valid_outline() }),
        ))
        .await
        .unwrap();
    let asset_id = body_json(resp).await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    wait_until_rendered(&app.router, &asset_id).await;

    let mut updated_outline = valid_outline();
    updated_outline["title"] = json!("Projektupdate v2");
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/assets/{asset_id}/versions"),
            json!({ "outline": updated_outline, "note": "Korrektur" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let version = body_json(resp).await;
    assert_eq!(version["version"], 2);
    assert_eq!(version["note"], "Korrektur");

    let detail = wait_until_rendered(&app.router, &asset_id).await;
    assert_eq!(detail["asset"]["current_version"], 2);
    assert_eq!(detail["asset"]["status"], "ready");
}
