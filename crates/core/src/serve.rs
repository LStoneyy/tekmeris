use std::sync::Arc;

use tokio::net::TcpListener;

use crate::config::Config;
use crate::llm::http_client;
use crate::retrieval::{self, vector, Embedder, Reranker};
use crate::sources::{self, ChainIngestor, ChunkIndexer, NoopIndexer};
use crate::state::{self, AppState};
use crate::{api, db};

#[cfg(feature = "local-embeddings")]
const DEFAULT_EMBEDDING_MODEL: &str = "multilingual-e5-small";
#[cfg(feature = "local-embeddings")]
const DEFAULT_RERANKER_MODEL: &str = "bge-reranker-v2-m3";

/// Builds the embedder/reranker pair from settings. Outside the
/// `local-embeddings` feature there is no real model to build, so this
/// always returns `(None, None)` and search runs FTS-only.
#[cfg(feature = "local-embeddings")]
async fn build_embedder_and_reranker(
    pool: &sqlx::SqlitePool,
    config: &Config,
) -> anyhow::Result<(Option<Arc<dyn Embedder>>, Option<Arc<dyn Reranker>>)> {
    if !config.local_models {
        return Ok((None, None));
    }
    use crate::retrieval::fastembed::{confine_hf_downloads, FastEmbedder, FastReranker};

    let settings = db::settings::get_all(pool).await?;
    let models_dir = config.data_dir.join("models");
    confine_hf_downloads(&models_dir);

    let embedding_model = settings
        .get("embedding.model")
        .and_then(|v| v.as_str())
        .unwrap_or(DEFAULT_EMBEDDING_MODEL)
        .to_string();
    let embedder: Arc<dyn Embedder> =
        Arc::new(FastEmbedder::new(&embedding_model, models_dir.clone())?);

    let reranker_enabled = settings
        .get("reranker.enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let reranker: Option<Arc<dyn Reranker>> = if reranker_enabled {
        let reranker_model = settings
            .get("reranker.model")
            .and_then(|v| v.as_str())
            .unwrap_or(DEFAULT_RERANKER_MODEL)
            .to_string();
        Some(Arc::new(FastReranker::new(&reranker_model, models_dir)?))
    } else {
        None
    };

    Ok((Some(embedder), reranker))
}

#[cfg(not(feature = "local-embeddings"))]
async fn build_embedder_and_reranker(
    _pool: &sqlx::SqlitePool,
    _config: &Config,
) -> anyhow::Result<(Option<Arc<dyn Embedder>>, Option<Arc<dyn Reranker>>)> {
    Ok((None, None))
}

/// Builds application state for `config`: opens the SQLite pool (creating
/// the data directories and running migrations as needed) and wires up the
/// default provider factory.
pub async fn build_state(config: &Config) -> anyhow::Result<AppState> {
    vector::ensure_vec_extension_registered();
    let pool = db::init_pool(config).await?;
    // Any source still `pending`/`processing` here belongs to a run that
    // crashed or was killed mid-ingest: its background task is gone and
    // nothing will ever move it past that status on its own.
    if let Err(err) = sources::fail_interrupted_sources(&pool).await {
        tracing::error!(error = %err, "failed to mark interrupted sources as failed");
    }
    let http_client = http_client::build_client(http_client::HttpTimeouts::default());
    let provider_factory = state::default_provider_factory(http_client.clone());
    let ingestor = Arc::new(ChainIngestor::new(pool.clone(), http_client.clone()));

    let (embedder, reranker) = build_embedder_and_reranker(&pool, config).await?;

    // Loading the embedding model (and, heavier still, the reranker) can
    // take minutes the first time it has to download ~2 GB of weights.
    // Doing that inline in the first search would hold up whatever chat
    // triggered it for just as long, so it happens once in the
    // background instead; `hybrid_search` already copes with an embedder
    // or reranker that isn't ready yet.
    if embedder.is_some() || reranker.is_some() {
        let embedder = embedder.clone();
        let reranker = reranker.clone();
        tokio::spawn(async move {
            if let Some(embedder) = &embedder {
                if let Err(err) = embedder.embed_query("warm up").await {
                    tracing::warn!(error = %err, "embedder warm-up failed");
                }
            }
            if let Some(reranker) = &reranker {
                if let Err(err) = reranker
                    .rerank("warm up", vec!["warm up".to_string()])
                    .await
                {
                    tracing::warn!(error = %err, "reranker warm-up failed");
                }
            }
        });
    }

    let indexer: Arc<dyn ChunkIndexer> = match &embedder {
        Some(embedder) => {
            let rebuilt = vector::ensure_index_for_embedder(&pool, embedder.as_ref()).await?;
            let indexer: Arc<dyn ChunkIndexer> =
                Arc::new(retrieval::VectorIndexer::new(embedder.clone()));
            if rebuilt {
                let pool = pool.clone();
                let indexer = indexer.clone();
                tokio::spawn(async move {
                    if let Err(err) =
                        retrieval::reindex_all_ready_sources(&pool, indexer.as_ref()).await
                    {
                        tracing::error!(error = %err, "background reindex after model change failed");
                    }
                });
            }
            indexer
        }
        None => Arc::new(NoopIndexer),
    };

    Ok(AppState {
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
        tools: Arc::new(crate::tools::ToolRegistry::builtin()),
        running_turns: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
    })
}

/// Builds state and serves the API on an already-bound listener. Letting
/// the caller bind the listener (e.g. to port 0) lets it learn the actual
/// port before `serve` ever starts handling requests.
pub async fn serve(config: Config, listener: TcpListener) -> anyhow::Result<()> {
    let state = build_state(&config).await?;
    let app = api::router(state);
    axum::serve(listener, app).await?;
    Ok(())
}
