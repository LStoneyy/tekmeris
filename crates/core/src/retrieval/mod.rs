pub mod embed;
pub mod indexer;
pub mod mock;
pub mod search;
pub mod vector;

#[cfg(feature = "local-embeddings")]
pub mod fastembed;

pub use embed::{Embedder, Reranker};
pub use indexer::{reindex_all_ready_sources, VectorIndexer};
pub use search::{hybrid_search, ChunkInfo, SearchHit, SearchParams, SourceInfo};
