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
}

/// Scores how relevant each of a set of documents is to a query. Higher
/// is more relevant; scores are not required to be in any fixed range.
#[async_trait]
pub trait Reranker: Send + Sync {
    /// Stable identifier for the underlying model.
    fn id(&self) -> String;

    async fn rerank(&self, query: &str, documents: Vec<String>) -> anyhow::Result<Vec<f32>>;
}
