use crate::common;

use std::io::Write;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use common::{body_bytes, body_json, build, build_without_embedder, TestApp};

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

fn delete_request(uri: &str) -> Request<Body> {
    Request::builder()
        .method("DELETE")
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}

fn multipart_request(uri: &str, filename: &str, bytes: &[u8]) -> Request<Body> {
    let boundary = "tekmeris-test-boundary";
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

/// Builds a tiny but valid multi-page PDF by hand, mirroring the fixture
/// used by the fallback ingestor's own unit tests.
fn minimal_pdf(pages_text: &[&str]) -> Vec<u8> {
    let n = pages_text.len();
    let mut buf: Vec<u8> = Vec::new();
    let mut offsets: Vec<usize> = vec![0];

    buf.extend_from_slice(b"%PDF-1.4\n");

    offsets.push(buf.len());
    buf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    let kids: String = (0..n)
        .map(|i| format!("{} 0 R", 3 + i))
        .collect::<Vec<_>>()
        .join(" ");
    offsets.push(buf.len());
    buf.extend_from_slice(
        format!("2 0 obj\n<< /Type /Pages /Kids [{kids}] /Count {n} >>\nendobj\n").as_bytes(),
    );

    let font_obj = 3 + 2 * n;

    for i in 0..n {
        let obj_num = 3 + i;
        let content_obj = 3 + n + i;
        offsets.push(buf.len());
        buf.extend_from_slice(
            format!(
                "{obj_num} 0 obj\n<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 {font_obj} 0 R >> >> /MediaBox [0 0 612 792] /Contents {content_obj} 0 R >>\nendobj\n"
            )
            .as_bytes(),
        );
    }

    for (i, text) in pages_text.iter().enumerate() {
        let obj_num = 3 + n + i;
        let escaped = text
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        let content = format!("BT /F1 24 Tf 72 712 Td ({escaped}) Tj ET");
        offsets.push(buf.len());
        buf.extend_from_slice(
            format!(
                "{obj_num} 0 obj\n<< /Length {} >>\nstream\n{content}\nendstream\nendobj\n",
                content.len()
            )
            .as_bytes(),
        );
    }

    offsets.push(buf.len());
    buf.extend_from_slice(
        format!(
            "{font_obj} 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n"
        )
        .as_bytes(),
    );

    let total_objects = font_obj + 1;
    let xref_offset = buf.len();
    buf.extend_from_slice(format!("xref\n0 {total_objects}\n").as_bytes());
    buf.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets.iter().skip(1) {
        buf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    buf.extend_from_slice(
        format!(
            "trailer\n<< /Size {total_objects} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF"
        )
        .as_bytes(),
    );

    buf
}

fn minimal_docx(paragraphs: &[&str]) -> Vec<u8> {
    let mut body = String::new();
    for text in paragraphs {
        body.push_str(&format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>"));
    }
    let document_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:body>{body}</w:body>
</w:document>"#
    );

    let mut buf = Vec::new();
    {
        let cursor = std::io::Cursor::new(&mut buf);
        let mut zip = zip::ZipWriter::new(cursor);
        let options: zip::write::FileOptions<'_, '_, ()> =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file("word/document.xml", options).unwrap();
        zip.write_all(document_xml.as_bytes()).unwrap();
        zip.finish().unwrap();
    }
    buf
}

/// Polls `GET /sources/{id}` until its status leaves `pending`/`processing`
/// (or a short deadline is hit), so tests don't race the background
/// ingestion task spawned by the upload endpoint itself.
async fn wait_for_terminal_status(app: &common::TestApp, source_id: &str) -> serde_json::Value {
    for _ in 0..800 {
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

async fn create_project(app: &common::TestApp) -> String {
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/projects",
            json!({ "name": "Test Project" }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn upload_each_type_ingests_to_ready_with_pages() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "paper.pdf",
            minimal_pdf(&["Seite eins Inhalt", "Seite zwei Inhalt"]),
        ),
        ("notes.docx", minimal_docx(&["Erster Absatz im Dokument."])),
        (
            "readme.md",
            b"# Titel\n\nEin Absatz mit Umlauten ae oe ue.\n".to_vec(),
        ),
        ("plain.txt", b"Nur reiner Text in einer Datei.".to_vec()),
    ];

    for (filename, bytes) in cases {
        let resp = app
            .router
            .clone()
            .oneshot(multipart_request(
                &format!("/api/projects/{project_id}/sources"),
                filename,
                &bytes,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED, "upload of {filename}");
        let body = body_json(resp).await;
        assert_eq!(body["status"], "pending");
        let source_id = body["id"].as_str().unwrap().to_string();

        let body = wait_for_terminal_status(&app, &source_id).await;
        assert_eq!(body["status"], "ready", "source {filename} should be ready");
        assert!(body["chunk_count"].as_i64().unwrap() > 0);

        let resp = app
            .router
            .clone()
            .oneshot(get_request(&format!(
                "/api/sources/{source_id}/chunks?offset=0&limit=50"
            )))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let chunks = body_json(resp).await;
        let chunks = chunks.as_array().unwrap();
        assert!(!chunks.is_empty());
        if filename.ends_with(".pdf") {
            assert!(chunks.iter().any(|c| c["page_from"].as_i64().is_some()));
        }
    }
}

#[tokio::test]
async fn unsupported_extension_is_rejected_with_422() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(multipart_request(
            &format!("/api/projects/{project_id}/sources"),
            "image.png",
            b"not really a pdf",
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn list_get_patch_delete_round_trip_and_file_is_removed_from_disk() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(multipart_request(
            &format!("/api/projects/{project_id}/sources"),
            "note.txt",
            b"Ein kurzer Text zum Testen.",
        ))
        .await
        .unwrap();
    let body = body_json(resp).await;
    let source_id = body["id"].as_str().unwrap().to_string();
    let rel_path = body["file_path"].as_str().unwrap().to_string();
    let abs_path = app.state.files_dir.join(&rel_path);
    assert!(abs_path.exists());

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/projects/{project_id}/sources")))
        .await
        .unwrap();
    let list = body_json(resp).await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/sources/{source_id}"),
            json!({ "title": "Neuer Titel", "year": 2024 }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let patched = body_json(resp).await;
    assert_eq!(patched["title"], "Neuer Titel");
    assert_eq!(patched["year"], 2024);

    let resp = app
        .router
        .clone()
        .oneshot(delete_request(&format!("/api/sources/{source_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    assert!(!abs_path.exists());

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/sources/{source_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn chunk_endpoints_return_text_and_neighbors() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(multipart_request(
            &format!("/api/projects/{project_id}/sources"),
            "doc.md",
            b"# A\n\nErster Absatz.\n\n# B\n\nZweiter Absatz.\n",
        ))
        .await
        .unwrap();
    let body = body_json(resp).await;
    let source_id = body["id"].as_str().unwrap().to_string();
    let body = wait_for_terminal_status(&app, &source_id).await;
    assert_eq!(body["status"], "ready");

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!(
            "/api/sources/{source_id}/chunks?offset=0&limit=50"
        )))
        .await
        .unwrap();
    let chunks = body_json(resp).await;
    let chunks = chunks.as_array().unwrap();
    assert!(chunks.len() >= 2);
    let first_id = chunks[0]["id"].as_str().unwrap().to_string();
    let second_id = chunks[1]["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/chunks/{first_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let chunk = body_json(resp).await;
    assert_eq!(chunk["source"]["id"], source_id);
    assert_eq!(chunk["prev_chunk_id"], serde_json::Value::Null);
    assert_eq!(chunk["next_chunk_id"], second_id);
}

#[tokio::test]
async fn fts_table_is_in_sync_after_insert_and_delete() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(multipart_request(
            &format!("/api/projects/{project_id}/sources"),
            "note.txt",
            b"Ein einzigartiges Suchwortxyz steht hier.",
        ))
        .await
        .unwrap();
    let body = body_json(resp).await;
    let source_id = body["id"].as_str().unwrap().to_string();
    let body = wait_for_terminal_status(&app, &source_id).await;
    assert_eq!(body["status"], "ready");

    let hits: Vec<(i64,)> =
        sqlx::query_as("SELECT rowid FROM chunks_fts WHERE chunks_fts MATCH ?1")
            .bind("Suchwortxyz")
            .fetch_all(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(hits.len(), 1);

    app.router
        .clone()
        .oneshot(delete_request(&format!("/api/sources/{source_id}")))
        .await
        .unwrap();

    let hits_after: Vec<(i64,)> =
        sqlx::query_as("SELECT rowid FROM chunks_fts WHERE chunks_fts MATCH ?1")
            .bind("Suchwortxyz")
            .fetch_all(&app.state.pool)
            .await
            .unwrap();
    assert!(hits_after.is_empty());
}

#[tokio::test]
async fn deleting_project_removes_its_files_directory() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(multipart_request(
            &format!("/api/projects/{project_id}/sources"),
            "note.txt",
            b"Text.",
        ))
        .await
        .unwrap();
    let body = body_json(resp).await;
    let rel_path = body["file_path"].as_str().unwrap().to_string();
    let abs_path = app.state.files_dir.join(&rel_path);
    assert!(abs_path.exists());

    let project_dir = app.state.files_dir.join(&project_id);
    assert!(project_dir.exists());

    let resp = app
        .router
        .clone()
        .oneshot(delete_request(&format!("/api/projects/{project_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    assert!(!project_dir.exists());
}

#[tokio::test]
async fn source_routes_require_auth() {
    let app = build(Some("secret-token")).await;
    let resp = app
        .router
        .clone()
        .oneshot(get_request("/api/projects/does-not-matter/sources"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn source_file_route_serves_the_original_bytes() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let original = b"Originaler Dateiinhalt.".to_vec();
    let resp = app
        .router
        .clone()
        .oneshot(multipart_request(
            &format!("/api/projects/{project_id}/sources"),
            "note.txt",
            &original,
        ))
        .await
        .unwrap();
    let body = body_json(resp).await;
    let source_id = body["id"].as_str().unwrap().to_string();

    let resp = app
        .router
        .clone()
        .oneshot(get_request(&format!("/api/sources/{source_id}/file")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_DISPOSITION).unwrap(),
        "inline"
    );
    let bytes = body_bytes(resp).await;
    assert_eq!(bytes.to_vec(), original);
}

/// Uploads `files` concurrently (each on its own task, none awaiting the
/// previous one's background ingest), then waits for every resulting
/// source to leave `pending`/`processing`. Returns the terminal body for
/// each, in the same order as `files`.
async fn upload_concurrently_and_wait(
    app: &TestApp,
    project_id: &str,
    files: Vec<(&'static str, Vec<u8>)>,
) -> Vec<serde_json::Value> {
    let uploads = files.into_iter().map(|(filename, bytes)| {
        let router = app.router.clone();
        let uri = format!("/api/projects/{project_id}/sources");
        tokio::spawn(async move {
            let resp = router
                .oneshot(multipart_request(&uri, filename, &bytes))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::CREATED, "upload of {filename}");
            body_json(resp).await["id"].as_str().unwrap().to_string()
        })
    });
    let source_ids: Vec<String> = futures::future::join_all(uploads)
        .await
        .into_iter()
        .map(|r| r.unwrap())
        .collect();

    let waits = source_ids
        .iter()
        .map(|id| wait_for_terminal_status(app, id));
    futures::future::join_all(waits).await
}

#[tokio::test]
async fn concurrent_uploads_all_reach_ready_with_embedder() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let files: Vec<(&str, Vec<u8>)> = vec![
        ("a.md", b"# Eins\n\nErster Inhalt zum Indexieren.".to_vec()),
        ("b.md", b"# Zwei\n\nZweiter Inhalt zum Indexieren.".to_vec()),
        ("c.txt", b"Dritter Inhalt als reiner Text.".to_vec()),
        ("d.txt", b"Vierter Inhalt als reiner Text.".to_vec()),
    ];

    let bodies = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        upload_concurrently_and_wait(&app, &project_id, files),
    )
    .await
    .expect("all concurrent sources should reach a terminal status within 20s");

    for body in bodies {
        assert_eq!(body["status"], "ready", "source should be ready: {body}");
        assert!(body["chunk_count"].as_i64().unwrap() > 0);
    }
}

#[tokio::test]
async fn concurrent_uploads_all_reach_ready_without_embedder() {
    let app = build_without_embedder(None).await;
    let project_id = create_project(&app).await;

    let files: Vec<(&str, Vec<u8>)> = vec![
        ("a.md", b"# Eins\n\nErster Inhalt zum Indexieren.".to_vec()),
        ("b.md", b"# Zwei\n\nZweiter Inhalt zum Indexieren.".to_vec()),
        ("c.txt", b"Dritter Inhalt als reiner Text.".to_vec()),
        ("d.txt", b"Vierter Inhalt als reiner Text.".to_vec()),
    ];

    let bodies = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        upload_concurrently_and_wait(&app, &project_id, files),
    )
    .await
    .expect("all concurrent sources should reach a terminal status within 20s");

    for body in bodies {
        assert_eq!(body["status"], "ready", "source should be ready: {body}");
        assert!(body["chunk_count"].as_i64().unwrap() > 0);
    }
}

/// A source with no stored file makes `ingest_source` return an `Err`
/// (not panic); `spawn_ingest` must still turn that into a `failed`
/// status with the error message, instead of leaving it in `processing`
/// forever.
#[tokio::test]
async fn ingest_error_marks_source_failed_instead_of_leaving_it_processing() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let source =
        tekmeris_core::db::sources::create(&app.state.pool, &project_id, "text", "No file", None)
            .await
            .unwrap();

    tekmeris_core::sources::service::spawn_ingest(app.state.clone(), source.id.clone());

    let body = wait_for_terminal_status(&app, &source.id).await;
    assert_eq!(body["status"], "failed");
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("has no stored file"),
        "unexpected error: {body}"
    );
}

/// Simulates a crashed/restarted process: a source left in `processing`
/// (no background task will ever come back to it) must be swept to
/// `failed` with the German "interrupted" message the next time the app
/// starts up.
#[tokio::test]
async fn fail_interrupted_sources_resets_stale_pending_and_processing_rows() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let pending =
        tekmeris_core::db::sources::create(&app.state.pool, &project_id, "text", "Pending", None)
            .await
            .unwrap();
    let processing = tekmeris_core::db::sources::create(
        &app.state.pool,
        &project_id,
        "text",
        "Processing",
        None,
    )
    .await
    .unwrap();
    tekmeris_core::db::sources::set_status(&app.state.pool, &processing.id, "processing", None)
        .await
        .unwrap();
    let ready =
        tekmeris_core::db::sources::create(&app.state.pool, &project_id, "text", "Ready", None)
            .await
            .unwrap();
    tekmeris_core::db::sources::set_status(&app.state.pool, &ready.id, "ready", None)
        .await
        .unwrap();

    let affected = tekmeris_core::sources::fail_interrupted_sources(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(affected, 2);

    for id in [&pending.id, &processing.id] {
        let record = tekmeris_core::db::sources::get(&app.state.pool, id)
            .await
            .unwrap();
        assert_eq!(record.status, "failed");
        assert_eq!(
            record.error.as_deref(),
            Some("Verarbeitung wurde unterbrochen. Bitte erneut versuchen.")
        );
    }

    let ready_record = tekmeris_core::db::sources::get(&app.state.pool, &ready.id)
        .await
        .unwrap();
    assert_eq!(ready_record.status, "ready");
    assert_eq!(ready_record.error, None);
}
