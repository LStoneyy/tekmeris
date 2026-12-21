//! Literature search: OpenAlex, Crossref and Semantic Scholar merged
//! into one ranked, de-duplicated list, plus importing a hit as a
//! project source (optionally fetching its open-access PDF via
//! Unpaywall).

pub mod import;
pub mod merge;
pub mod providers;
pub mod types;
pub mod unpaywall;

use std::sync::Arc;

use sqlx::SqlitePool;

pub use import::{import_record, import_record_with_options, ImportError};
pub use merge::{search_all, LitSearchResult, ProviderError};
pub use providers::{
    build_http_client, CrossrefProvider, LitError, LiteratureProvider, OpenAlexProvider,
    SemanticScholarProvider, DEFAULT_CROSSREF_BASE, DEFAULT_OPENALEX_BASE,
    DEFAULT_SEMANTIC_SCHOLAR_BASE,
};
pub use types::{normalize_doi, normalize_title, LitAuthor, LitKind, LitRecord};
pub use unpaywall::DEFAULT_UNPAYWALL_BASE;

use crate::db::settings;
use crate::state::AppState;

/// Base URLs for every provider plus Unpaywall. Defaults to the real
/// services; `AppState::literature_override` swaps all of them for a
/// test's mock server.
#[derive(Debug, Clone)]
pub struct LiteratureBaseUrls {
    pub openalex: String,
    pub crossref: String,
    pub semantic_scholar: String,
    pub unpaywall: String,
}

impl Default for LiteratureBaseUrls {
    fn default() -> Self {
        Self {
            openalex: DEFAULT_OPENALEX_BASE.to_string(),
            crossref: DEFAULT_CROSSREF_BASE.to_string(),
            semantic_scholar: DEFAULT_SEMANTIC_SCHOLAR_BASE.to_string(),
            unpaywall: DEFAULT_UNPAYWALL_BASE.to_string(),
        }
    }
}

/// Settings read fresh for every search/import call.
#[derive(Debug, Clone, Default)]
pub struct LiteratureSettings {
    /// Unlocks `mailto` on OpenAlex/Crossref requests and the Unpaywall
    /// lookup. `None` when `literature.contact_email` is unset or blank.
    pub contact_email: Option<String>,
    /// Restricts which providers run, by name
    /// (`openalex`/`crossref`/`semantic_scholar`). `None` means every
    /// provider is enabled.
    pub enabled: Option<Vec<String>>,
}

pub async fn load_settings(pool: &SqlitePool) -> LiteratureSettings {
    let all = settings::get_all(pool).await.unwrap_or_default();
    let contact_email = all
        .get("literature.contact_email")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let enabled = all
        .get("literature.providers")
        .and_then(|v| v.as_str())
        .map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|list| !list.is_empty());
    LiteratureSettings {
        contact_email,
        enabled,
    }
}

fn is_enabled(settings: &LiteratureSettings, name: &str) -> bool {
    match &settings.enabled {
        Some(list) => list.iter().any(|p| p == name),
        None => true,
    }
}

/// Builds the providers `settings` enables, pointed at `base_urls`.
pub fn build_providers(
    http: reqwest::Client,
    base_urls: &LiteratureBaseUrls,
    settings: &LiteratureSettings,
) -> Vec<Arc<dyn LiteratureProvider>> {
    let mut providers: Vec<Arc<dyn LiteratureProvider>> = Vec::new();
    if is_enabled(settings, "openalex") {
        providers.push(Arc::new(OpenAlexProvider::new(
            http.clone(),
            base_urls.openalex.clone(),
            settings.contact_email.clone(),
        )));
    }
    if is_enabled(settings, "crossref") {
        providers.push(Arc::new(CrossrefProvider::new(
            http.clone(),
            base_urls.crossref.clone(),
            settings.contact_email.clone(),
        )));
    }
    if is_enabled(settings, "semantic_scholar") {
        providers.push(Arc::new(SemanticScholarProvider::new(
            http.clone(),
            base_urls.semantic_scholar.clone(),
        )));
    }
    providers
}

/// Resolves the base URLs to use: a test's override, or the real
/// services.
pub fn base_urls_for(state: &AppState) -> LiteratureBaseUrls {
    state.literature_override.clone().unwrap_or_default()
}

/// Runs the full configured search for `state`: reads settings, builds
/// whichever providers are enabled against the right base URLs, and
/// merges their hits. `only` further restricts to these provider names
/// (on top of whatever `literature.providers` already disabled), when
/// given - used for the API's per-request `providers` filter.
pub async fn search(
    state: &AppState,
    query: &str,
    limit: usize,
    only: Option<&[String]>,
) -> LitSearchResult {
    let settings = load_settings(&state.pool).await;
    let base_urls = base_urls_for(state);
    let http = build_http_client();
    let mut providers = build_providers(http, &base_urls, &settings);
    if let Some(only) = only {
        providers.retain(|p| only.iter().any(|name| name == p.name()));
    }
    search_all(&providers, query, limit).await
}
