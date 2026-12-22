//! `PUT /api/settings/embedding.*` must trigger a background vector index
//! sync (so a model/dimension change is picked up without a restart)
//! without making the request itself wait on it.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use tekmeris_core::llm::{LlmProvider, MockProvider};
use tekmeris_core::retrieval::{vector, Embedder, RemoteEmbedder, VectorIndexer};
use tekmeris_core::sources::{ChainIngestor, ChunkIndexer};
use tekmeris_core::state::ProviderFactory;
use tekmeris_core::{api, db, AppState, Config};

fn put_request(uri: &str, value: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method("PUT")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(value.to_string()))
        .unwrap()
}

async fn build_state_with_remote_embedder(data_dir: &std::path::Path) -> AppState {
    let config = Config {
        data_dir: data_dir.to_path_buf(),
        bind: "127.0.0.1:0".parse().unwrap(),
        token: None,
        cors_origins: Vec::new(),
        local_models: false,
        tectonic_program: None,
        officecli_program: None,
        law_base_url: None,
    };
    vector::ensure_vec_extension_registered();
    let pool = db::init_pool(&config).await.expect("init pool");

    let mock = Arc::new(MockProvider::new());
    let provider_factory: ProviderFactory =
        Arc::new(move |_record| mock.clone() as Arc<dyn LlmProvider>);
    let http_client = reqwest::Client::new();
    let ingestor = Arc::new(ChainIngestor::new(pool.clone(), http_client.clone()));

    let embedder: Arc<dyn Embedder> =
        Arc::new(RemoteEmbedder::new(pool.clone(), http_client.clone()));
    let indexer: Arc<dyn ChunkIndexer> = Arc::new(VectorIndexer::new(embedder.clone()));

    AppState {
        pool,
        token: None,
        provider_factory,
        http_client,
        cors_origins: Vec::new(),
        ingestor,
        indexer,
        files_dir: config.files_dir(),
        embedder: Some(embedder),
        reranker: None,
        search_override: None,
        literature_override: None,
        zotero_override: None,
        recipe_fetch_override: None,
        tools: Arc::new(tekmeris_core::tools::ToolRegistry::builtin()),
        running_turns: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        vector_sync_running: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        renderer: Arc::new(tekmeris_core::docs::typst::LocalTypstRenderer),
        latex: Arc::new(tekmeris_core::docs::latex::TectonicEngine::new(
            None,
            std::env::temp_dir(),
            std::env::temp_dir(),
        )),
        office: Arc::new(tekmeris_core::docs::office::OfficeCliEngine::new(
            None,
            std::env::temp_dir(),
        )),
        laws: Arc::new(tekmeris_core::legal::GiiLawProvider::default()),
        cases: Arc::new(tekmeris_core::legal::OpenLegalDataProvider::default()),
    }
}

#[tokio::test]
async fn embedding_setting_put_triggers_a_background_sync() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/embeddings"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "embedding": [0.1, 0.2, 0.3], "index": 0 }]
        })))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().expect("create temp data dir");
    let state = build_state_with_remote_embedder(tmp.path()).await;
    let router = api::router(state.clone());

    // Mode and base URL first (each PUT itself also starts with
    // `embedding.`, so each already triggers its own - harmless, since
    // not fully configured yet - sync attempt).
    let resp = router
        .clone()
        .oneshot(put_request("/api/settings/embedding.mode", json!("remote")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = router
        .clone()
        .oneshot(put_request(
            "/api/settings/embedding.base_url",
            json!(server.uri()),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // This is the PUT that actually completes the configuration; the
    // response must come back right away, well before the background
    // probe against the (slow-ish, networked) mock server could finish.
    let started = std::time::Instant::now();
    let resp = router
        .clone()
        .oneshot(put_request(
            "/api/settings/embedding.model",
            json!("test-model"),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the PUT must return immediately, not wait for the sync"
    );

    // The embedder is shared (same `Arc`) between the router's state and
    // this test's `state`, so once the spawned sync has probed it, this
    // reflects it too - poll briefly instead of sleeping a fixed amount.
    let embedder = state.embedder.as_ref().unwrap();
    for _ in 0..200 {
        if embedder.is_ready() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        embedder.is_ready(),
        "the background sync should have probed the now fully configured embedder"
    );
}
