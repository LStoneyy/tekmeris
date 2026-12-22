use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

use crate::db::providers::ProviderRecord;
use crate::docs::latex::LatexEngine;
use crate::docs::office::OfficeEngine;
use crate::docs::typst::TypstRenderer;
use crate::legal::LawProvider;
use crate::literature::LiteratureBaseUrls;
use crate::llm::{LlmProvider, OllamaProvider, OpenAiCompatProvider};
use crate::retrieval::{Embedder, Reranker};
use crate::sources::{ChunkIndexer, DocumentIngestor};
use crate::tools::ToolRegistry;
use crate::web::SearchProvider;
use crate::zotero::ZoteroClient;

/// Builds an `Arc<dyn LlmProvider>` for a stored provider row. Kept
/// pluggable so API/integration tests can inject a `MockProvider`
/// regardless of what `kind` a test fixture row declares.
pub type ProviderFactory = Arc<dyn Fn(&ProviderRecord) -> Arc<dyn LlmProvider> + Send + Sync>;

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub token: Option<String>,
    pub provider_factory: ProviderFactory,
    pub http_client: reqwest::Client,
    /// Origins the router should answer CORS preflights for. Empty means
    /// no CORS layer is added at all.
    pub cors_origins: Vec<String>,
    /// Extracts structured text from uploaded source files.
    pub ingestor: Arc<dyn DocumentIngestor>,
    /// Gets a source's chunks indexed for retrieval once they are stored.
    pub indexer: Arc<dyn ChunkIndexer>,
    /// Directory uploaded source files are stored under, one
    /// `<project_id>/sources/<source_id>.<ext>` file per source.
    pub files_dir: PathBuf,
    /// Turns text into vectors for the vector index. `None` means search
    /// falls back to FTS only (no `local-embeddings` feature, or no
    /// model configured).
    pub embedder: Option<Arc<dyn Embedder>>,
    /// Reorders hybrid search candidates by relevance. `None` means the
    /// reciprocal-rank-fusion order is kept as is.
    pub reranker: Option<Arc<dyn Reranker>>,
    /// Test-only override for the web search backend, used instead of
    /// looking `search.backend` up in the `settings` table. `None`
    /// outside tests.
    pub search_override: Option<Arc<dyn SearchProvider>>,
    /// Test-only override for the literature provider/Unpaywall base
    /// URLs, used instead of the real services. `None` outside tests.
    pub literature_override: Option<LiteratureBaseUrls>,
    /// Test-only override for the Zotero client, used instead of looking
    /// `zotero.*` settings up and building a real `LocalZotero`/
    /// `WebZotero`. `None` outside tests.
    pub zotero_override: Option<Arc<dyn ZoteroClient>>,
    /// Test-only override for the `FetchOptions` the `literature_review`
    /// recipe's own source imports use (letting its open-access PDF
    /// download reach a local wiremock server, the same seam
    /// `import_record_with_options` already offers library callers).
    /// `None` outside tests, where the recipe keeps the real SSRF guard
    /// via `FetchOptions::default()`.
    pub recipe_fetch_override: Option<crate::web::FetchOptions>,
    /// Every tool the agent loop can hand to the model.
    pub tools: Arc<ToolRegistry>,
    /// The agent turn currently running for a chat, keyed by chat id, so
    /// a cancel request or a second message on the same chat can find it.
    pub running_turns: Arc<Mutex<HashMap<String, CancellationToken>>>,
    /// Guards `retrieval::sync_vector_index` against two runs overlapping
    /// (e.g. the startup task and a settings-triggered sync, or two
    /// `embedding.*` writes in quick succession): `true` for the whole
    /// duration of one run, including any reindexing it triggers.
    pub vector_sync_running: Arc<std::sync::atomic::AtomicBool>,
    /// Compiles Typst asset sources to PDF + SVG previews.
    pub renderer: Arc<dyn TypstRenderer>,
    /// Compiles LaTeX asset sources to PDF via the external `tectonic`.
    /// `available()` is `false` when no `tectonic` was found at startup.
    pub latex: Arc<dyn LatexEngine>,
    /// Builds `.pptx` slide decks via the external `officecli`.
    /// `available()` is `false` when no `officecli` was found at startup.
    pub office: Arc<dyn OfficeEngine>,
    /// Looks up and fetches German federal laws from
    /// gesetze-im-internet.de (a `GiiLawProvider` outside tests; tests
    /// inject a wiremock-backed one or a fake).
    pub laws: Arc<dyn LawProvider>,
    /// Searches and fetches case law from Open Legal Data (an
    /// `OpenLegalDataProvider` outside tests; tests inject a
    /// wiremock-backed one or a fake).
    pub cases: Arc<dyn crate::legal::CaseLawProvider>,
}

/// Default factory used outside tests: picks the provider implementation
/// by `kind`. `quiet_client` has no idle/read timeout and is used only for
/// the non-streamed chat request, which stays silent until the whole
/// answer is ready.
pub fn default_provider_factory(
    client: reqwest::Client,
    quiet_client: reqwest::Client,
) -> ProviderFactory {
    Arc::new(move |record: &ProviderRecord| -> Arc<dyn LlmProvider> {
        match record.kind.as_str() {
            "ollama" => Arc::new(OllamaProvider::new(
                client.clone(),
                quiet_client.clone(),
                record.base_url.clone(),
            )),
            _ => Arc::new(OpenAiCompatProvider::new(
                client.clone(),
                quiet_client.clone(),
                record.base_url.clone(),
                record.api_key.clone(),
            )),
        }
    })
}
