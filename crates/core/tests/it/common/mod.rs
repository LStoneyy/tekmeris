use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use tekmeris_core::db;
use tekmeris_core::docs::latex::{LatexEngine, LatexOutput, RenderError as LatexRenderError};
use tekmeris_core::docs::office::{OfficeEngine, OfficeOutput};
use tekmeris_core::docs::outline::SlideOutline;
use tekmeris_core::legal::{
    parse_law_xml, CaseDocument, CaseHit, CaseLawError, CaseLawProvider, FetchLawError,
    GiiLawProvider, IndexError, LawDocument, LawIndexEntry, LawProvider, Norm, NormParagraph,
};
use tekmeris_core::llm::{LlmProvider, MockProvider};
use tekmeris_core::retrieval::mock::{HashEmbedder, OverlapReranker};
use tekmeris_core::retrieval::{vector, Embedder, Reranker, VectorIndexer};
use tekmeris_core::sources::{ChainIngestor, ChunkIndexer};
use tekmeris_core::state::ProviderFactory;
use tekmeris_core::{api, AppState, Config};

/// What a [`FakeLatexEngine`] does for every `compile` call.
#[derive(Debug, Clone)]
enum FakeLatexOutcome {
    /// A minimal but valid PDF, so callers that only check for the `%PDF`
    /// signature accept it.
    Ready,
    Failing(String),
    Missing,
    /// Never resolves. Lets a test observe a version stuck in
    /// `rendering` deterministically, instead of racing the (near-
    /// instant) `Ready`/`Failing` outcomes.
    Hanging,
}

/// A `LatexEngine` test double: never runs a real `tectonic`, just
/// returns whichever canned outcome the test configured. Defaults to
/// [`FakeLatexOutcome::Ready`] so most tests never have to think about it.
pub struct FakeLatexEngine {
    outcome: FakeLatexOutcome,
}

impl Default for FakeLatexEngine {
    fn default() -> Self {
        Self {
            outcome: FakeLatexOutcome::Ready,
        }
    }
}

impl FakeLatexEngine {
    pub fn failing(message: impl Into<String>) -> Self {
        Self {
            outcome: FakeLatexOutcome::Failing(message.into()),
        }
    }

    pub fn missing() -> Self {
        Self {
            outcome: FakeLatexOutcome::Missing,
        }
    }

    pub fn hanging() -> Self {
        Self {
            outcome: FakeLatexOutcome::Hanging,
        }
    }
}

#[async_trait]
impl LatexEngine for FakeLatexEngine {
    async fn compile(
        &self,
        _main_tex: &str,
        _files: &[(String, Vec<u8>)],
    ) -> Result<LatexOutput, LatexRenderError> {
        match &self.outcome {
            FakeLatexOutcome::Ready => Ok(LatexOutput {
                pdf: b"%PDF-1.4\n%%EOF".to_vec(),
                log: String::new(),
            }),
            FakeLatexOutcome::Failing(message) => Err(LatexRenderError::Compile(message.clone())),
            FakeLatexOutcome::Missing => Err(LatexRenderError::EngineMissing),
            FakeLatexOutcome::Hanging => {
                std::future::pending::<()>().await;
                unreachable!("pending future never resolves")
            }
        }
    }

    fn available(&self) -> bool {
        !matches!(self.outcome, FakeLatexOutcome::Missing)
    }
}

/// What a [`FakeOfficeEngine`] does for every `build_pptx` call.
#[derive(Debug, Clone)]
enum FakeOfficeOutcome {
    /// A minimal but valid `.pptx` (the ZIP magic bytes) plus one fake
    /// SVG page per slide (including the title slide), so callers that
    /// only check for those signatures accept it.
    Ready,
    Failing(String),
    Missing,
}

/// An `OfficeEngine` test double: never runs the real `officecli`, just
/// returns whichever canned outcome the test configured. Defaults to
/// [`FakeOfficeOutcome::Ready`] so most tests never have to think about it.
pub struct FakeOfficeEngine {
    outcome: FakeOfficeOutcome,
}

impl Default for FakeOfficeEngine {
    fn default() -> Self {
        Self {
            outcome: FakeOfficeOutcome::Ready,
        }
    }
}

impl FakeOfficeEngine {
    pub fn failing(message: impl Into<String>) -> Self {
        Self {
            outcome: FakeOfficeOutcome::Failing(message.into()),
        }
    }

    pub fn missing() -> Self {
        Self {
            outcome: FakeOfficeOutcome::Missing,
        }
    }
}

#[async_trait]
impl OfficeEngine for FakeOfficeEngine {
    async fn build_pptx(&self, outline: &SlideOutline) -> Result<OfficeOutput, LatexRenderError> {
        match &self.outcome {
            FakeOfficeOutcome::Ready => Ok(OfficeOutput {
                file: b"PK-fake-pptx-bytes".to_vec(),
                svg_pages: (0..=outline.slides.len())
                    .map(|_| "<svg>fake page</svg>".to_string())
                    .collect(),
            }),
            FakeOfficeOutcome::Failing(message) => Err(LatexRenderError::Office(message.clone())),
            FakeOfficeOutcome::Missing => Err(LatexRenderError::OfficeEngineMissing),
        }
    }

    fn available(&self) -> bool {
        !matches!(self.outcome, FakeOfficeOutcome::Missing)
    }
}

/// Dimension the test suite's `HashEmbedder` uses. Small on purpose, the
/// hashing scheme doesn't need anywhere near real embedding sizes.
const TEST_EMBEDDING_DIM: usize = 32;

/// A router + state wired to a temp-directory SQLite db and a shared
/// `MockProvider` the tests can script directly, regardless of what `kind`
/// a provider fixture row declares.
pub struct TestApp {
    pub router: Router,
    pub state: AppState,
    pub mock: Arc<MockProvider>,
    _tmp: tempfile::TempDir,
}

pub async fn build(token: Option<&str>) -> TestApp {
    build_with_cors(token, &[]).await
}

pub async fn build_with_cors(token: Option<&str>, cors_origins: &[&str]) -> TestApp {
    build_inner(token, cors_origins, true).await
}

/// Like `build`, but with no embedder/reranker at all, so search degrades
/// to FTS-only exactly as it does outside the `local-embeddings` feature.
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
        tectonic_program: None,
        officecli_program: None,
        law_base_url: None,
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
        latex: Arc::new(FakeLatexEngine::default()),
        office: Arc::new(FakeOfficeEngine::default()),
        laws: Arc::new(GiiLawProvider::default()),
        cases: Arc::new(tekmeris_core::legal::OpenLegalDataProvider::default()),
    };
    let router = api::router(state.clone());

    TestApp {
        router,
        state,
        mock,
        _tmp: tmp,
    }
}

pub async fn body_bytes(resp: axum::response::Response) -> bytes::Bytes {
    use http_body_util::BodyExt;
    resp.into_body().collect().await.unwrap().to_bytes()
}

pub async fn body_json(resp: axum::response::Response) -> serde_json::Value {
    let bytes = body_bytes(resp).await;
    serde_json::from_slice(&bytes).unwrap()
}

pub async fn body_text(resp: axum::response::Response) -> String {
    let bytes = body_bytes(resp).await;
    String::from_utf8(bytes.to_vec()).unwrap()
}

const USTG_FIXTURE: &str = include_str!("../../fixtures/laws/ustg-excerpt.xml");

/// A `LawProvider` test double backed by the UStG excerpt fixture,
/// instead of a real `gesetze-im-internet.de` request. `fetch`'s
/// `build_date` and whether every call fails are both mutable through
/// shared interior state, so a test can simulate "unchanged upstream",
/// "law changed" and "upstream unreachable" without touching the
/// network.
pub struct FakeLawProvider {
    doc: std::sync::Mutex<LawDocument>,
    /// A small synthetic UStDV excerpt (no DTD fixture needed for it:
    /// just the Absätze the `invoice_items_research` recipe's rule table
    /// relies on), served under [`Self::USTDV_SLUG`].
    ustdv_doc: LawDocument,
    failing: std::sync::atomic::AtomicBool,
}

impl FakeLawProvider {
    /// The slug the UStG fixture is served under.
    pub const SLUG: &'static str = "ustg_1980";
    /// The slug the synthetic UStDV excerpt is served under.
    pub const USTDV_SLUG: &'static str = "ustdv_1980";

    fn ustdv_fixture() -> LawDocument {
        LawDocument {
            slug: Self::USTDV_SLUG.to_string(),
            abbreviation: "UStDV".to_string(),
            title: "Umsatzsteuer-Durchführungsverordnung".to_string(),
            build_date: "1".to_string(),
            status_note: None,
            norms: vec![
                Norm {
                    designation: "§ 31".to_string(),
                    heading: Some("Rechnungsangaben".to_string()),
                    paragraphs: vec![NormParagraph {
                        number: Some("1".to_string()),
                        text: "(1) Testtext § 31 Abs. 1 UStDV.".to_string(),
                    }],
                },
                Norm {
                    designation: "§ 33".to_string(),
                    heading: Some("Kleinbetragsrechnungen".to_string()),
                    paragraphs: vec![NormParagraph {
                        number: None,
                        text: "Testtext § 33 UStDV.".to_string(),
                    }],
                },
                Norm {
                    designation: "§ 34a".to_string(),
                    heading: Some("Rechnungen von Kleinunternehmern".to_string()),
                    paragraphs: vec![NormParagraph {
                        number: None,
                        text: "Testtext § 34a UStDV.".to_string(),
                    }],
                },
            ],
        }
    }

    pub fn fixture() -> Self {
        let doc = parse_law_xml(USTG_FIXTURE, Self::SLUG).expect("parse UStG fixture");
        Self {
            doc: std::sync::Mutex::new(doc),
            ustdv_doc: Self::ustdv_fixture(),
            failing: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Changes the fixture's `build_date`, so the next `fetch` looks like
    /// an upstream update (or, left as is, an unchanged law).
    pub fn set_build_date(&self, build_date: &str) {
        self.doc.lock().unwrap().build_date = build_date.to_string();
    }

    /// Makes every subsequent `fetch`/`index` call fail, standing in for
    /// an unreachable upstream.
    pub fn set_failing(&self, failing: bool) {
        self.failing
            .store(failing, std::sync::atomic::Ordering::SeqCst);
    }
}

#[async_trait]
impl LawProvider for FakeLawProvider {
    async fn index(&self) -> Result<Vec<LawIndexEntry>, IndexError> {
        if self.failing.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(IndexError::Network("fake provider set to fail".into()));
        }
        Ok(vec![
            LawIndexEntry {
                slug: Self::SLUG.to_string(),
                title: "Umsatzsteuergesetz".to_string(),
            },
            LawIndexEntry {
                slug: Self::USTDV_SLUG.to_string(),
                title: "Umsatzsteuer-Durchführungsverordnung".to_string(),
            },
            LawIndexEntry {
                slug: "bgb".to_string(),
                title: "Bürgerliches Gesetzbuch".to_string(),
            },
        ])
    }

    async fn fetch(&self, slug: &str) -> Result<LawDocument, FetchLawError> {
        if self.failing.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(FetchLawError::Network("fake provider set to fail".into()));
        }
        if slug == Self::SLUG {
            return Ok(self.doc.lock().unwrap().clone());
        }
        if slug == Self::USTDV_SLUG {
            return Ok(self.ustdv_doc.clone());
        }
        Err(FetchLawError::NotFound)
    }
}

/// A `CaseLawProvider` test double: `search` always returns one fixed
/// hit, `get` returns a fixed document for [`Self::ID`] and
/// [`CaseLawError::NotFound`] for anything else, standing in for Open
/// Legal Data without a network call.
pub struct FakeCaseLawProvider {
    failing: std::sync::atomic::AtomicBool,
}

impl FakeCaseLawProvider {
    pub const ID: &'static str = "208571";

    pub fn new() -> Self {
        Self {
            failing: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Makes every subsequent call fail, standing in for an unreachable
    /// upstream.
    pub fn set_failing(&self, failing: bool) {
        self.failing
            .store(failing, std::sync::atomic::Ordering::SeqCst);
    }
}

#[async_trait]
impl CaseLawProvider for FakeCaseLawProvider {
    async fn search(&self, _query: &str, limit: usize) -> Result<Vec<CaseHit>, CaseLawError> {
        if self.failing.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(CaseLawError::Network("fake provider set to fail".into()));
        }
        Ok(vec![CaseHit {
            id: Self::ID.to_string(),
            court: "FGK".to_string(),
            date: Some("2012-06-26".to_string()),
            decision_type: Some("Urteil".to_string()),
            snippets: vec!["… Kleinunternehmer …".to_string()],
            url: "https://de.openlegaldata.io/case/fg-koln-2012-06-26-3-k-296107/".to_string(),
        }]
        .into_iter()
        .take(limit)
        .collect())
    }

    async fn get(&self, id: &str) -> Result<CaseDocument, CaseLawError> {
        if self.failing.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(CaseLawError::Network("fake provider set to fail".into()));
        }
        if id != Self::ID {
            return Err(CaseLawError::NotFound);
        }
        Ok(CaseDocument {
            id: Self::ID.to_string(),
            slug: "fg-koln-2012-06-26-3-k-296107".to_string(),
            court_name: "Finanzgericht Köln".to_string(),
            file_number: Some("3 K 2961/07".to_string()),
            date: Some("2012-06-26".to_string()),
            decision_type: Some("Urteil".to_string()),
            ecli: Some("ECLI:DE:FGK:2012:0626.3K2961.07.00".to_string()),
            text: "Die Klage wird abgewiesen.".to_string(),
            url: "https://de.openlegaldata.io/case/fg-koln-2012-06-26-3-k-296107/".to_string(),
        })
    }
}
