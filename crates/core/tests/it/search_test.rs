use crate::common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

use common::{body_json, build, build_without_embedder, TestApp};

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
    let boundary = "tekmeris-search-test-boundary";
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
            json!({ "name": "Test Project" }),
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

async fn search(app: &TestApp, project_id: &str, body: serde_json::Value) -> serde_json::Value {
    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/search"),
            body,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await
}

const MIETRECHT_MD: &str = "# Mietrecht\n\nDer Vermieter muss die Mietsache in einem vertragsgemaessen Zustand ueberlassen. Kuendigungsfristen im Mietrecht sind gesetzlich geregelt und schuetzen den Mieter vor kurzfristigem Verlust der Wohnung.\n";
const STEUERRECHT_MD: &str = "# Steuerrecht\n\nDie Einkommensteuer wird auf das zu versteuernde Einkommen erhoben. Steuerpflichtige muessen ihre Steuererklaerung fristgerecht beim Finanzamt einreichen.\n";

#[tokio::test]
async fn returns_the_right_chunk_first_with_section_metadata() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;
    upload_markdown(&app, &project_id, "steuerrecht.md", STEUERRECHT_MD).await;

    let result = search(
        &app,
        &project_id,
        json!({ "query": "Kuendigungsfrist Mietrecht" }),
    )
    .await;
    let hits = result["hits"].as_array().unwrap();
    assert!(!hits.is_empty());
    assert_eq!(hits[0]["chunk"]["section"], "Mietrecht");
    assert!(hits[0]["chunk"]["text"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("mietrecht"));
}

#[tokio::test]
async fn hits_never_come_from_another_project() {
    let app = build(None).await;
    let project_a = create_project(&app).await;
    let project_b = create_project(&app).await;
    upload_markdown(&app, &project_a, "mietrecht.md", MIETRECHT_MD).await;
    upload_markdown(&app, &project_b, "mietrecht-b.md", MIETRECHT_MD).await;

    let result = search(&app, &project_a, json!({ "query": "Mietrecht" })).await;
    let hits = result["hits"].as_array().unwrap();
    assert!(!hits.is_empty());
    for hit in hits {
        assert_eq!(hit["source"]["id"], hits[0]["source"]["id"]);
    }
    // every hit's source must actually belong to project_a; fetch the
    // source record to check, since the hit body itself doesn't carry
    // project_id.
    for hit in hits {
        let source_id = hit["source"]["id"].as_str().unwrap();
        let resp = app
            .router
            .clone()
            .oneshot(get_request(&format!("/api/sources/{source_id}")))
            .await
            .unwrap();
        let body = body_json(resp).await;
        assert_eq!(body["project_id"], project_a);
    }
}

#[tokio::test]
async fn source_ids_filter_restricts_hits() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let mietrecht_id = upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;
    let steuerrecht_id = upload_markdown(&app, &project_id, "steuerrecht.md", STEUERRECHT_MD).await;

    let result = search(
        &app,
        &project_id,
        json!({ "query": "Mietrecht", "source_ids": [steuerrecht_id] }),
    )
    .await;
    let hits = result["hits"].as_array().unwrap();
    for hit in hits {
        assert_ne!(hit["source"]["id"], mietrecht_id);
    }
}

#[tokio::test]
async fn deleting_a_source_removes_its_vectors_and_fts_rows() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let mietrecht_id = upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;
    upload_markdown(&app, &project_id, "steuerrecht.md", STEUERRECHT_MD).await;

    let status_before = app
        .router
        .clone()
        .oneshot(get_request("/api/retrieval/status"))
        .await
        .unwrap();
    let status_before = body_json(status_before).await;
    let indexed_before = status_before["indexed_chunks"].as_i64().unwrap();
    assert!(indexed_before > 0);

    let resp = app
        .router
        .clone()
        .oneshot(delete_request(&format!("/api/sources/{mietrecht_id}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let status_after = app
        .router
        .clone()
        .oneshot(get_request("/api/retrieval/status"))
        .await
        .unwrap();
    let status_after = body_json(status_after).await;
    let indexed_after = status_after["indexed_chunks"].as_i64().unwrap();
    assert!(indexed_after < indexed_before);

    let result = search(&app, &project_id, json!({ "query": "Mietrecht" })).await;
    for hit in result["hits"].as_array().unwrap() {
        assert_ne!(hit["source"]["id"], mietrecht_id);
    }
}

#[tokio::test]
async fn reingest_replaces_vectors_without_duplicates() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    let source_id = upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    let status_before = body_json(
        app.router
            .clone()
            .oneshot(get_request("/api/retrieval/status"))
            .await
            .unwrap(),
    )
    .await;
    let indexed_before = status_before["indexed_chunks"].as_i64().unwrap();

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/sources/{source_id}/reingest"),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    wait_for_ready(&app, &source_id).await;

    let status_after = body_json(
        app.router
            .clone()
            .oneshot(get_request("/api/retrieval/status"))
            .await
            .unwrap(),
    )
    .await;
    let indexed_after = status_after["indexed_chunks"].as_i64().unwrap();
    assert_eq!(indexed_before, indexed_after);

    let result = search(&app, &project_id, json!({ "query": "Mietrecht" })).await;
    let hits = result["hits"].as_array().unwrap();
    let ids: std::collections::HashSet<&str> = hits
        .iter()
        .map(|h| h["chunk"]["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), hits.len(), "no duplicate chunk ids in results");
}

#[tokio::test]
async fn changing_embedder_dimension_triggers_a_rebuild() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    let status_before = body_json(
        app.router
            .clone()
            .oneshot(get_request("/api/retrieval/status"))
            .await
            .unwrap(),
    )
    .await;
    assert!(status_before["indexed_chunks"].as_i64().unwrap() > 0);

    let bigger = tekmeris_core::retrieval::mock::HashEmbedder::new(64);
    let rebuilt =
        tekmeris_core::retrieval::vector::ensure_index_for_embedder(&app.state.pool, &bigger)
            .await
            .unwrap();
    assert!(rebuilt);

    let status_after = body_json(
        app.router
            .clone()
            .oneshot(get_request("/api/retrieval/status"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status_after["indexed_chunks"].as_i64().unwrap(), 0);
}

#[tokio::test]
async fn search_is_fts_only_when_there_is_no_embedder() {
    let app = build_without_embedder(None).await;
    let project_id = create_project(&app).await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    let status = body_json(
        app.router
            .clone()
            .oneshot(get_request("/api/retrieval/status"))
            .await
            .unwrap(),
    )
    .await;
    assert!(status["embedder"].is_null());

    let result = search(&app, &project_id, json!({ "query": "Mietrecht" })).await;
    let hits = result["hits"].as_array().unwrap();
    assert!(!hits.is_empty());
    assert!(hits[0]["vector_rank"].is_null());
    assert!(!hits[0]["fts_rank"].is_null());
}

#[tokio::test]
async fn malicious_fts_syntax_in_the_query_does_not_error() {
    let app = build(None).await;
    let project_id = create_project(&app).await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    for query in [
        "Mietrecht\" OR 1=1 --",
        "foo* AND bar NEAR(baz)",
        "\"\"\"\"",
        "(((",
    ] {
        let resp = app
            .router
            .clone()
            .oneshot(json_request(
                "POST",
                &format!("/api/projects/{project_id}/search"),
                json!({ "query": query }),
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "query {query:?} should not error"
        );
    }
}

#[tokio::test]
async fn empty_query_is_rejected_with_422() {
    let app = build(None).await;
    let project_id = create_project(&app).await;

    let resp = app
        .router
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/projects/{project_id}/search"),
            json!({ "query": "   " }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn retrieval_status_reports_mode_and_configured_from_settings() {
    let app = build(None).await;

    let status = body_json(
        app.router
            .clone()
            .oneshot(get_request("/api/retrieval/status"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status["mode"], "remote");
    assert_eq!(status["configured"], false);

    tekmeris_core::db::settings::set(
        &app.state.pool,
        "embedding.base_url",
        &json!("http://example.invalid"),
    )
    .await
    .unwrap();
    tekmeris_core::db::settings::set(&app.state.pool, "embedding.model", &json!("test-model"))
        .await
        .unwrap();

    let status = body_json(
        app.router
            .clone()
            .oneshot(get_request("/api/retrieval/status"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status["mode"], "remote");
    assert_eq!(status["configured"], true);
}

#[tokio::test]
async fn retrieval_status_loading_is_false_until_remote_embedding_is_configured() {
    // `build_without_embedder` gives a state with no embedder at all;
    // swapping in a real but never-probed `RemoteEmbedder` reproduces the
    // "unconfigured, permanently not-ready" placeholder the default
    // settings-driven setup actually uses.
    let app = build_without_embedder(None).await;
    let mut state = app.state.clone();
    state.embedder = Some(Arc::new(tekmeris_core::retrieval::RemoteEmbedder::new(
        state.pool.clone(),
        state.http_client.clone(),
    )));
    let router = tekmeris_core::api::router(state.clone());

    let status = body_json(
        router
            .clone()
            .oneshot(get_request("/api/retrieval/status"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status["configured"], false);
    assert_eq!(
        status["loading"], false,
        "an unconfigured embedder must not read as perpetually loading"
    );

    tekmeris_core::db::settings::set(
        &state.pool,
        "embedding.base_url",
        &json!("http://example.invalid"),
    )
    .await
    .unwrap();
    tekmeris_core::db::settings::set(&state.pool, "embedding.model", &json!("test-model"))
        .await
        .unwrap();

    let status = body_json(
        router
            .clone()
            .oneshot(get_request("/api/retrieval/status"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status["configured"], true);
    assert_eq!(
        status["loading"], true,
        "a configured but never-probed embedder is still loading"
    );
}

#[tokio::test]
async fn hybrid_search_falls_back_to_fts_only_while_the_embedder_is_not_ready() {
    use tekmeris_core::retrieval::mock::{HashEmbedder, NotReadyEmbedder, NotReadyReranker};
    use tekmeris_core::retrieval::{hybrid_search, Embedder, Reranker, SearchParams};

    let app = build(None).await;
    let project_id = create_project(&app).await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    let not_ready_embedder = NotReadyEmbedder(HashEmbedder::new(32));
    let not_ready_reranker = NotReadyReranker;
    assert!(!not_ready_embedder.is_ready());
    assert!(!not_ready_reranker.is_ready());

    let params = SearchParams::new(project_id, "Mietrecht");
    let hits = hybrid_search(
        &app.state.pool,
        Some(&not_ready_embedder),
        Some(&not_ready_reranker),
        params,
    )
    .await
    .unwrap();

    assert!(!hits.is_empty(), "FTS alone should still find the chunk");
    assert!(
        hits[0].vector_rank.is_none(),
        "vector candidates should be skipped while the embedder is not ready"
    );
    assert!(
        hits[0].rerank_score.is_none(),
        "reranking should be skipped while the reranker is not ready"
    );
}

/// Reports itself ready (unlike `NotReadyEmbedder`) but takes far longer
/// to answer a query than any sane timeout, standing in for an embedder
/// that's busy working through a long indexing batch.
struct SlowEmbedder {
    inner: tekmeris_core::retrieval::mock::HashEmbedder,
    delay: std::time::Duration,
}

#[async_trait::async_trait]
impl tekmeris_core::retrieval::Embedder for SlowEmbedder {
    fn id(&self) -> String {
        "slow".to_string()
    }

    fn dim(&self) -> usize {
        self.inner.dim
    }

    async fn embed_passages(&self, texts: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>> {
        self.inner.embed_passages(texts).await
    }

    async fn embed_query(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        tokio::time::sleep(self.delay).await;
        self.inner.embed_query(text).await
    }
}

#[tokio::test]
async fn hybrid_search_falls_back_to_fts_only_when_the_embedder_times_out() {
    use tekmeris_core::retrieval::mock::HashEmbedder;
    use tekmeris_core::retrieval::{hybrid_search, SearchParams};

    let app = build(None).await;
    let project_id = create_project(&app).await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    let slow_embedder = SlowEmbedder {
        inner: HashEmbedder::new(32),
        delay: std::time::Duration::from_secs(60),
    };

    let mut params = SearchParams::new(project_id, "Mietrecht");
    params.embed_timeout = std::time::Duration::from_millis(50);
    let hits = hybrid_search(&app.state.pool, Some(&slow_embedder), None, params)
        .await
        .unwrap();

    assert!(!hits.is_empty(), "FTS alone should still find the chunk");
    assert!(
        hits[0].vector_rank.is_none(),
        "vector candidates should be skipped once the embedder times out"
    );
}

/// Reports itself ready and reports `prepare()` as succeeding, but every
/// embedding call errors - standing in for a remote embedding service
/// that answers but then fails the actual request.
struct ErroringEmbedder {
    inner: tekmeris_core::retrieval::mock::HashEmbedder,
}

#[async_trait::async_trait]
impl tekmeris_core::retrieval::Embedder for ErroringEmbedder {
    fn id(&self) -> String {
        "erroring".to_string()
    }

    fn dim(&self) -> usize {
        self.inner.dim
    }

    async fn embed_passages(&self, _texts: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>> {
        anyhow::bail!("embedding service returned an error")
    }

    async fn embed_query(&self, _text: &str) -> anyhow::Result<Vec<f32>> {
        anyhow::bail!("embedding service returned an error")
    }
}

#[tokio::test]
async fn hybrid_search_falls_back_to_fts_only_when_the_query_embedding_errors() {
    use tekmeris_core::retrieval::mock::HashEmbedder;
    use tekmeris_core::retrieval::{hybrid_search, SearchParams};

    let app = build(None).await;
    let project_id = create_project(&app).await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    let erroring_embedder = ErroringEmbedder {
        inner: HashEmbedder::new(32),
    };

    let params = SearchParams::new(project_id, "Mietrecht");
    let hits = hybrid_search(&app.state.pool, Some(&erroring_embedder), None, params)
        .await
        .unwrap();

    assert!(!hits.is_empty(), "FTS alone should still find the chunk");
    assert!(
        hits[0].vector_rank.is_none(),
        "vector candidates should be skipped once the query embedding errors"
    );
}

/// `prepare()` fails as if the embedding service itself were
/// unreachable, standing in for `RemoteEmbedder` against a dead server.
struct UnreachableEmbedder {
    inner: tekmeris_core::retrieval::mock::HashEmbedder,
}

#[async_trait::async_trait]
impl tekmeris_core::retrieval::Embedder for UnreachableEmbedder {
    fn id(&self) -> String {
        "unreachable".to_string()
    }

    fn dim(&self) -> usize {
        self.inner.dim
    }

    async fn embed_passages(&self, texts: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>> {
        self.inner.embed_passages(texts).await
    }

    async fn embed_query(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        self.inner.embed_query(text).await
    }

    async fn prepare(&self) -> anyhow::Result<bool> {
        anyhow::bail!("embedding service unreachable")
    }
}

#[tokio::test]
async fn hybrid_search_falls_back_to_fts_only_when_prepare_errors() {
    use tekmeris_core::retrieval::mock::HashEmbedder;
    use tekmeris_core::retrieval::{hybrid_search, SearchParams};

    let app = build(None).await;
    let project_id = create_project(&app).await;
    upload_markdown(&app, &project_id, "mietrecht.md", MIETRECHT_MD).await;

    let unreachable_embedder = UnreachableEmbedder {
        inner: HashEmbedder::new(32),
    };

    let params = SearchParams::new(project_id, "Mietrecht");
    let hits = hybrid_search(&app.state.pool, Some(&unreachable_embedder), None, params)
        .await
        .unwrap();

    assert!(!hits.is_empty(), "FTS alone should still find the chunk");
    assert!(
        hits[0].vector_rank.is_none(),
        "vector candidates should be skipped once prepare() errors"
    );
}
