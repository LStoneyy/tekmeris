use std::sync::Arc;

use tokio::net::TcpListener;

use crate::config::Config;
use crate::llm::http_client;
use crate::sources::{ChainIngestor, NoopIndexer};
use crate::state::{self, AppState};
use crate::{api, db};

/// Builds application state for `config`: opens the SQLite pool (creating
/// the data directories and running migrations as needed) and wires up the
/// default provider factory.
pub async fn build_state(config: &Config) -> anyhow::Result<AppState> {
    let pool = db::init_pool(config).await?;
    let http_client = http_client::build_client(http_client::HttpTimeouts::default());
    let provider_factory = state::default_provider_factory(http_client.clone());
    let ingestor = Arc::new(ChainIngestor::new(pool.clone(), http_client.clone()));
    Ok(AppState {
        pool,
        token: config.token.clone(),
        provider_factory,
        http_client,
        cors_origins: config.cors_origins.clone(),
        ingestor,
        indexer: Arc::new(NoopIndexer),
        files_dir: config.files_dir(),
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
