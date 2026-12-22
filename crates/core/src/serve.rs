use std::sync::Arc;

use tokio::net::TcpListener;

use crate::config::Config;
use crate::db::assets as db_assets;
use crate::docs::latex::{locate_tectonic, LatexEngine, TectonicEngine};
use crate::docs::office::{locate_officecli, OfficeCliEngine, OfficeEngine};
use crate::llm::http_client;
use crate::retrieval::{self, vector, Embedder, Reranker};
use crate::sources::service::INTERRUPTED_MESSAGE;
use crate::sources::{self, ChainIngestor, ChunkIndexer, NoopIndexer};
use crate::state::{self, AppState};
use crate::{api, db};

#[cfg(feature = "local-embeddings")]
const DEFAULT_EMBEDDING_MODEL: &str = "multilingual-e5-small";
#[cfg(feature = "local-embeddings")]
const DEFAULT_RERANKER_MODEL: &str = "bge-reranker-v2-m3";

/// Builds the local ONNX embedder/reranker pair when compiled with the
/// `local-embeddings` feature, `config.local_models` is set, and
/// `embedding.mode` is `local`. Returns `Ok(None)` otherwise, leaving the
/// caller to fall back to [`retrieval::RemoteEmbedder`].
#[cfg(feature = "local-embeddings")]
async fn local_embedder_and_reranker(
    pool: &sqlx::SqlitePool,
    config: &Config,
) -> anyhow::Result<Option<(Arc<dyn Embedder>, Option<Arc<dyn Reranker>>)>> {
    if !config.local_models {
        return Ok(None);
    }
    let settings = db::settings::get_all(pool).await?;
    let mode = settings
        .get("embedding.mode")
        .and_then(|v| v.as_str())
        .unwrap_or("remote");
    if mode != "local" {
        return Ok(None);
    }

    use crate::retrieval::fastembed::{confine_hf_downloads, FastEmbedder, FastReranker};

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

    Ok(Some((embedder, reranker)))
}

#[cfg(not(feature = "local-embeddings"))]
async fn local_embedder_and_reranker(
    _pool: &sqlx::SqlitePool,
    _config: &Config,
) -> anyhow::Result<Option<(Arc<dyn Embedder>, Option<Arc<dyn Reranker>>)>> {
    Ok(None)
}

/// Builds the embedder/reranker pair. Defaults to a `RemoteEmbedder`
/// talking to whatever OpenAI-compatible `/embeddings` endpoint `settings`
/// (or, failing that, the configured LLM provider) points at - entirely
/// settings-driven, so it may turn out "not configured" at runtime
/// without anything here needing to change. Only falls back to the
/// bundled ONNX models via [`local_embedder_and_reranker`] when that
/// opts in (see there). Never returns `None` for the embedder:
/// `config.local_models == false` used to disable embedding outright, but
/// now only rules out the local path, not the remote one.
async fn build_embedder_and_reranker(
    pool: &sqlx::SqlitePool,
    config: &Config,
    http_client: reqwest::Client,
) -> anyhow::Result<(Option<Arc<dyn Embedder>>, Option<Arc<dyn Reranker>>)> {
    if let Some((embedder, reranker)) = local_embedder_and_reranker(pool, config).await? {
        return Ok((Some(embedder), reranker));
    }
    let embedder: Arc<dyn Embedder> =
        Arc::new(retrieval::RemoteEmbedder::new(pool.clone(), http_client));
    Ok((Some(embedder), None))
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
    // Same idea, for asset versions: one left `rendering` here belongs to
    // a LaTeX background compile whose task is gone because the process
    // crashed or was killed mid-run.
    if let Err(err) = db_assets::fail_interrupted_versions(&pool, INTERRUPTED_MESSAGE).await {
        tracing::error!(error = %err, "failed to mark interrupted asset versions as failed");
    }
    let timeouts = http_client::HttpTimeouts::default();
    let http_client = http_client::build_client(timeouts);
    let quiet_client = http_client::build_quiet_client(timeouts);
    let provider_factory = state::default_provider_factory(http_client.clone(), quiet_client);
    let ingestor = Arc::new(ChainIngestor::new(pool.clone(), http_client.clone()));

    let (embedder, reranker) =
        build_embedder_and_reranker(&pool, config, http_client.clone()).await?;

    let indexer: Arc<dyn ChunkIndexer> = match &embedder {
        Some(embedder) => Arc::new(retrieval::VectorIndexer::new(embedder.clone())),
        None => Arc::new(NoopIndexer),
    };

    let has_embedder_or_reranker = embedder.is_some() || reranker.is_some();

    let tectonic_program = locate_tectonic(config.tectonic_program.clone());
    let latex: Arc<dyn LatexEngine> = Arc::new(TectonicEngine::new(
        tectonic_program,
        config.data_dir.join("cache").join("tectonic"),
        config.data_dir.join("tmp"),
    ));

    let officecli_program = locate_officecli(config.officecli_program.clone());
    let office: Arc<dyn OfficeEngine> = Arc::new(OfficeCliEngine::new(
        officecli_program,
        config.data_dir.join("tmp"),
    ));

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
        tools: Arc::new(crate::tools::ToolRegistry::builtin()),
        running_turns: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        vector_sync_running: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        renderer: Arc::new(crate::docs::typst::LocalTypstRenderer),
        latex,
        office,
        laws: Arc::new(match &config.law_base_url {
            Some(base_url) => crate::legal::GiiLawProvider::new(base_url.clone()),
            None => crate::legal::GiiLawProvider::default(),
        }),
        cases: Arc::new(crate::legal::OpenLegalDataProvider::default()),
    };

    // Getting the embedder/reranker ready (loading local ONNX weights -
    // possibly downloading ~2 GB on first use - or reaching a remote
    // `/embeddings` endpoint and learning its dimension) can take a while
    // and, for a remote endpoint that isn't running yet, may simply fail.
    // Doing that inline here would hold up server startup for just as
    // long, so it happens once in the background instead; `hybrid_search`
    // and `VectorIndexer::index_source` already call `prepare()`
    // themselves and cope with it not being ready yet.
    if has_embedder_or_reranker {
        let background_state = state.clone();
        tokio::spawn(async move {
            retrieval::sync_vector_index(&background_state).await;
            if let Some(reranker) = &background_state.reranker {
                if let Err(err) = reranker
                    .rerank("warm up", vec!["warm up".to_string()])
                    .await
                {
                    tracing::warn!(error = %err, "reranker warm-up failed");
                }
            }
        });
    }

    // Keeps imported laws up to date: one pass right away, then every
    // 24h for the life of the process. A single source's failure is
    // logged and skipped (see `refresh_due_laws`), never fatal.
    tokio::spawn(crate::legal::spawn_periodic_refresh(
        state.clone(),
        crate::legal::DEFAULT_REFRESH_MAX_AGE,
        crate::legal::DEFAULT_REFRESH_INTERVAL,
    ));

    Ok(state)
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
