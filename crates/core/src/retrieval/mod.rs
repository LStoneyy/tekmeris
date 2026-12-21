pub mod embed;
pub mod indexer;
pub mod mock;
pub mod reference_list;
pub mod remote;
pub mod search;
pub mod vector;

#[cfg(feature = "local-embeddings")]
pub mod fastembed;
#[cfg(feature = "local-embeddings")]
pub mod model_store;

pub use embed::{Embedder, Reranker};
pub use indexer::{reindex_all_ready_sources, VectorIndexer};
pub use reference_list::{looks_like_glossary, looks_like_reference_list};
pub use remote::RemoteEmbedder;
pub use search::{hybrid_search, ChunkInfo, SearchHit, SearchParams, SourceInfo};
