use async_trait::async_trait;

/// Turns text into vectors for storage in / query against the vector
/// index. Implementations must be object-safe so `AppState` can hold one
/// behind `Arc<dyn Embedder>` and swap it for a mock in tests.
#[async_trait]
pub trait Embedder: Send + Sync {
    /// Stable identifier for the underlying model, used to detect a
    /// dimension/model change against what the vector index was built
    /// with.
    fn id(&self) -> String;

    /// Vector length this embedder produces. Must be constant for the
    /// lifetime of the embedder.
    fn dim(&self) -> usize;

    /// Embeds a batch of document/passage texts (as opposed to a search
    /// query; some models distinguish the two with different prefixes).
    async fn embed_passages(&self, texts: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>>;

    /// Embeds a single search query.
    async fn embed_query(&self, text: &str) -> anyhow::Result<Vec<f32>>;

    /// Makes sure `id()`/`dim()` can be trusted, refreshing whatever the
    /// implementation needs to refresh (settings, a learned dimension, ...)
    /// to get there. Callers must call this before relying on `id()`/
    /// `dim()`. Returns `Ok(false)` when the embedder is not configured
    /// (nothing to embed with), `Ok(true)` when `id()`/`dim()` are valid,
    /// and `Err` when the underlying service should be reachable but
    /// isn't. Implementations with nothing to prepare (mocks, anything
    /// valid the moment it is constructed) can keep the default.
    async fn prepare(&self) -> anyhow::Result<bool> {
        Ok(true)
    }

    /// Whether the underlying model is loaded and can serve requests
    /// without blocking on a download. Implementations that have nothing
    /// to load (mocks, anything that is ready the moment it is
    /// constructed) can keep the default.
    fn is_ready(&self) -> bool {
        true
    }
}

/// Scores how relevant each of a set of documents is to a query. Higher
/// is more relevant; scores are not required to be in any fixed range.
#[async_trait]
pub trait Reranker: Send + Sync {
    /// Stable identifier for the underlying model.
    fn id(&self) -> String;

    async fn rerank(&self, query: &str, documents: Vec<String>) -> anyhow::Result<Vec<f32>>;

    /// Whether the underlying model is loaded and can serve requests
    /// without blocking on a download. See [`Embedder::is_ready`].
    fn is_ready(&self) -> bool {
        true
    }
}
