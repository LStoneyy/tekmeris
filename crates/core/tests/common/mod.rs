use std::sync::Arc;

use axum::Router;
use tekmeris_core::db;
use tekmeris_core::llm::{LlmProvider, MockProvider};
use tekmeris_core::retrieval::mock::{HashEmbedder, OverlapReranker};
use tekmeris_core::retrieval::{vector, Embedder, Reranker, VectorIndexer};
use tekmeris_core::sources::{ChainIngestor, ChunkIndexer};
use tekmeris_core::state::ProviderFactory;
use tekmeris_core::{api, AppState, Config};

/// Dimension the test suite's `HashEmbedder` uses. Small on purpose, the
/// hashing scheme doesn't need anywhere near real embedding sizes.
const TEST_EMBEDDING_DIM: usize = 32;

/// A router + state wired to a temp-directory SQLite db and a shared
/// `MockProvider` the tests can script directly, regardless of what `kind`
/// a provider fixture row declares.
#[allow(dead_code)]
pub struct TestApp {
    pub router: Router,
    pub state: AppState,
    pub mock: Arc<MockProvider>,
    _tmp: tempfile::TempDir,
}

#[allow(dead_code)]
pub async fn build(token: Option<&str>) -> TestApp {
    build_with_cors(token, &[]).await
}

#[allow(dead_code)]
pub async fn build_with_cors(token: Option<&str>, cors_origins: &[&str]) -> TestApp {
    build_inner(token, cors_origins, true).await
}

/// Like `build`, but with no embedder/reranker at all, so search degrades
/// to FTS-only exactly as it does outside the `local-embeddings` feature.
#[allow(dead_code)]
pub async fn build_without_embedder(token: Option<&str>) -> TestApp {
    build_inner(token, &[], false).await
}

async fn build_inner(token: Option<&str>, cors_origins: &[&str], with_embedder: bool) -> TestApp {
    let tmp = tempfile::tempdir().expect("create temp data dir");
    let config = Config {
        data_dir: tmp.path().to_path_buf(),
        bind: "127.0.0.1:0".parse().unwrap(),
        token: token.map(|s| s.to_string()),
        cors_origins: cors_origins.iter().map(|s| s.to_string()).collect(),
        local_models: false,
    };
    vector::ensure_vec_extension_registered();
    let pool = db::init_pool(&config).await.expect("init pool");

    let mock = Arc::new(MockProvider::new());
    let mock_for_factory = mock.clone();
    let provider_factory: ProviderFactory =
        Arc::new(move |_record| mock_for_factory.clone() as Arc<dyn LlmProvider>);

    let http_client = reqwest::Client::new();
    let ingestor = Arc::new(ChainIngestor::new(pool.clone(), http_client.clone()));

    let mut indexer: Arc<dyn ChunkIndexer> = Arc::new(tekmeris_core::sources::NoopIndexer);
    let mut embedder: Option<Arc<dyn Embedder>> = None;
    let mut reranker: Option<Arc<dyn Reranker>> = None;
    if with_embedder {
        let e: Arc<dyn Embedder> = Arc::new(HashEmbedder::new(TEST_EMBEDDING_DIM));
        vector::ensure_index_for_embedder(&pool, e.as_ref())
            .await
            .expect("create vector index");
        indexer = Arc::new(VectorIndexer::new(e.clone()));
        embedder = Some(e);
        reranker = Some(Arc::new(OverlapReranker));
    }

    let state = AppState {
        pool,
        token: config.token.clone(),
        provider_factory,
        http_client,
        cors_origins: config.cors_origins.clone(),
        ingestor,
        indexer,
        files_dir: config.files_dir(),
        embedder,
        reranker,
        search_override: None,
        literature_override: None,
        zotero_override: None,
        recipe_fetch_override: None,
        tools: Arc::new(tekmeris_core::tools::ToolRegistry::builtin()),
        running_turns: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        vector_sync_running: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        renderer: Arc::new(tekmeris_core::docs::typst::LocalTypstRenderer),
    };
    let router = api::router(state.clone());

    TestApp {
        router,
        state,
        mock,
        _tmp: tmp,
    }
}

#[allow(dead_code)]
pub async fn body_bytes(resp: axum::response::Response) -> bytes::Bytes {
    use http_body_util::BodyExt;
    resp.into_body().collect().await.unwrap().to_bytes()
}

#[allow(dead_code)]
pub async fn body_json(resp: axum::response::Response) -> serde_json::Value {
    let bytes = body_bytes(resp).await;
    serde_json::from_slice(&bytes).unwrap()
}

#[allow(dead_code)]
pub async fn body_text(resp: axum::response::Response) -> String {
    let bytes = body_bytes(resp).await;
    String::from_utf8(bytes.to_vec()).unwrap()
}
