pub mod chain;
pub mod chunking;
pub mod docling;
pub mod fallback;
pub mod ingest;
pub mod service;

pub use chain::ChainIngestor;
pub use docling::DoclingIngestor;
pub use fallback::FallbackIngestor;
pub use ingest::{
    Block, DocumentIngestor, ExtractedDocument, ExtractedPage, IngestError, SourceKind,
};
pub use service::{fail_interrupted_sources, ChunkIndexer, NoopIndexer};
