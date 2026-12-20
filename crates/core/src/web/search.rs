use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use url::Url;

use crate::db::settings;

/// One hit from a web search provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub engine: Option<String>,
    pub published: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("keine Websuche konfiguriert: hinterlege eine SearXNG-URL oder einen Brave-API-Key in den Einstellungen")]
    NotConfigured,
    #[error(
        "JSON-Format in SearXNG nicht aktiviert: setze `search.formats` in der SearXNG-Konfiguration auf einen Wert, der \"json\" enthält"
    )]
    JsonFormatDisabled,
    #[error("Websuche hat zu lange gebraucht")]
    Timeout,
    #[error("Websuche wurde gedrosselt (zu viele Anfragen)")]
    RateLimited,
    #[error("Websuche-Anfrage fehlgeschlagen: {0}")]
    Http(String),
    #[error("Antwort der Websuche konnte nicht gelesen werden: {0}")]
    Parse(String),
}

/// A backend that can turn a query into a list of web results.
#[async_trait]
pub trait SearchProvider: Send + Sync {
    fn name(&self) -> &'static str;
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, SearchError>;
}

/// Normalises a URL for de-duplication: drops the fragment, trailing
/// slash and `utm_*` tracking parameters. Falls back to the input
/// unchanged if it does not parse as a URL at all.
pub fn normalize_url(raw: &str) -> String {
    let Ok(mut parsed) = Url::parse(raw) else {
        return raw.to_string();
    };
    parsed.set_fragment(None);

    let kept_pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| !k.starts_with("utm_"))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if kept_pairs.is_empty() {
        parsed.set_query(None);
    } else {
        let query = kept_pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        parsed.set_query(Some(&query));
    }

    let path = parsed.path().to_string();
    if path.len() > 1 && path.ends_with('/') {
        parsed.set_path(path.trim_end_matches('/'));
    }

    parsed.to_string()
}

/// De-duplicates `results` by normalised URL (first occurrence wins) and
/// truncates to `limit`.
pub fn dedupe_and_limit(results: Vec<SearchResult>, limit: usize) -> Vec<SearchResult> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for result in results {
        let key = normalize_url(&result.url);
        if seen.insert(key) {
            out.push(result);
        }
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// Strips HTML tags and decodes the handful of entities search engines
/// commonly leave in snippets.
pub fn clean_snippet(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub const DEFAULT_LIMIT: usize = 8;
pub const MAX_LIMIT: usize = 20;

pub struct SearxngProvider {
    pub base_url: String,
    pub http: reqwest::Client,
}

#[derive(Deserialize)]
struct SearxngResponse {
    #[serde(default)]
    results: Vec<SearxngResult>,
}

#[derive(Deserialize)]
struct SearxngResult {
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    engine: Option<String>,
    #[serde(default, rename = "publishedDate")]
    published_date: Option<String>,
}

#[async_trait]
impl SearchProvider for SearxngProvider {
    fn name(&self) -> &'static str {
        "searxng"
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, SearchError> {
        let base = self.base_url.trim_end_matches('/');
        let resp = self
            .http
            .get(format!("{base}/search"))
            .query(&[
                ("q", query),
                ("format", "json"),
                ("language", "de"),
                ("categories", "general"),
            ])
            .send()
            .await
            .map_err(map_reqwest_error)?;

        let status = resp.status();
        if status == reqwest::StatusCode::FORBIDDEN {
            return Err(SearchError::JsonFormatDisabled);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(SearchError::RateLimited);
        }
        if !status.is_success() {
            return Err(SearchError::Http(format!("status {status}")));
        }

        let body: SearxngResponse = resp
            .json()
            .await
            .map_err(|e| SearchError::Parse(e.to_string()))?;

        let results = body
            .results
            .into_iter()
            .map(|r| SearchResult {
                title: r.title,
                url: r.url,
                snippet: clean_snippet(&r.content),
                engine: r.engine,
                published: r.published_date,
            })
            .collect();
        Ok(dedupe_and_limit(results, limit))
    }
}

pub struct BraveProvider {
    pub api_key: String,
    pub http: reqwest::Client,
    /// Injectable so tests can point at a mock server instead of the real
    /// Brave API.
    pub base_url: String,
}

impl BraveProvider {
    pub fn new(api_key: String, http: reqwest::Client) -> Self {
        Self {
            api_key,
            http,
            base_url: "https://api.search.brave.com/res/v1/web/search".to_string(),
        }
    }
}

#[derive(Deserialize)]
struct BraveResponse {
    #[serde(default)]
    web: Option<BraveWeb>,
}

#[derive(Deserialize)]
struct BraveWeb {
    #[serde(default)]
    results: Vec<BraveResult>,
}

#[derive(Deserialize)]
struct BraveResult {
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    age: Option<String>,
}

#[async_trait]
impl SearchProvider for BraveProvider {
    fn name(&self) -> &'static str {
        "brave"
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, SearchError> {
        let resp = self
            .http
            .get(&self.base_url)
            .query(&[("q", query), ("count", &limit.to_string())])
            .header("X-Subscription-Token", &self.api_key)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(map_reqwest_error)?;

        let status = resp.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(SearchError::RateLimited);
        }
        if !status.is_success() {
            return Err(SearchError::Http(format!("status {status}")));
        }

        let body: BraveResponse = resp
            .json()
            .await
            .map_err(|e| SearchError::Parse(e.to_string()))?;

        let results = body
            .web
            .map(|w| w.results)
            .unwrap_or_default()
            .into_iter()
            .map(|r| SearchResult {
                title: r.title,
                url: r.url,
                snippet: clean_snippet(&r.description),
                engine: Some("brave".to_string()),
                published: r.age,
            })
            .collect();
        Ok(dedupe_and_limit(results, limit))
    }
}

fn map_reqwest_error(err: reqwest::Error) -> SearchError {
    if err.is_timeout() {
        SearchError::Timeout
    } else {
        SearchError::Http(err.to_string())
    }
}

/// Scripted provider for tests: returns whatever was configured,
/// regardless of the query.
pub struct MockSearchProvider {
    pub results: Vec<SearchResult>,
}

impl MockSearchProvider {
    pub fn new(results: Vec<SearchResult>) -> Self {
        Self { results }
    }
}

#[async_trait]
impl SearchProvider for MockSearchProvider {
    fn name(&self) -> &'static str {
        "mock"
    }

    async fn search(&self, _query: &str, limit: usize) -> Result<Vec<SearchResult>, SearchError> {
        Ok(dedupe_and_limit(self.results.clone(), limit))
    }
}

/// Builds the configured search provider from the `settings` table.
/// `search.backend` selects `"searxng"` or `"brave"`; anything else
/// (including unset / `"none"`) is `SearchError::NotConfigured`.
pub async fn resolve_search_provider(
    pool: &SqlitePool,
    http: reqwest::Client,
) -> Result<Arc<dyn SearchProvider>, SearchError> {
    let all = settings::get_all(pool)
        .await
        .map_err(|e| SearchError::Http(e.to_string()))?;

    let backend = all
        .get("search.backend")
        .and_then(|v| v.as_str())
        .unwrap_or("none")
        .to_string();

    match backend.as_str() {
        "searxng" => {
            let base_url = all
                .get("search.searxng_url")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            match base_url {
                Some(base_url) if !base_url.trim().is_empty() => {
                    Ok(Arc::new(SearxngProvider { base_url, http }))
                }
                _ => Err(SearchError::NotConfigured),
            }
        }
        "brave" => {
            let api_key = all
                .get("search.brave_api_key")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            match api_key {
                Some(api_key) if !api_key.trim().is_empty() => {
                    Ok(Arc::new(BraveProvider::new(api_key, http)))
                }
                _ => Err(SearchError::NotConfigured),
            }
        }
        _ => Err(SearchError::NotConfigured),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_drops_fragment_trailing_slash_and_utm() {
        let a = normalize_url("https://example.com/foo/?utm_source=x&b=1#section");
        let b = normalize_url("https://example.com/foo?b=1");
        assert_eq!(a, b);
    }

    #[test]
    fn normalize_keeps_root_slash() {
        assert_eq!(
            normalize_url("https://example.com/"),
            "https://example.com/"
        );
    }

    #[test]
    fn dedupe_keeps_first_and_respects_limit() {
        let results = vec![
            SearchResult {
                title: "A".into(),
                url: "https://example.com/x".into(),
                snippet: "".into(),
                engine: None,
                published: None,
            },
            SearchResult {
                title: "A dup".into(),
                url: "https://example.com/x/".into(),
                snippet: "".into(),
                engine: None,
                published: None,
            },
            SearchResult {
                title: "B".into(),
                url: "https://example.com/y".into(),
                snippet: "".into(),
                engine: None,
                published: None,
            },
        ];
        let out = dedupe_and_limit(results, 1);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "A");
    }

    #[test]
    fn clean_snippet_strips_tags_and_entities() {
        let raw = "<strong>Rust</strong> &amp; WebAssembly  is   great";
        assert_eq!(clean_snippet(raw), "Rust & WebAssembly is great");
    }

    #[tokio::test]
    async fn resolve_without_settings_is_not_configured() {
        let pool = crate::db::init_test_pool().await;
        let http = reqwest::Client::new();
        assert!(matches!(
            resolve_search_provider(&pool, http).await,
            Err(SearchError::NotConfigured)
        ));
    }

    #[tokio::test]
    async fn resolve_searxng_without_url_is_not_configured() {
        let pool = crate::db::init_test_pool().await;
        settings::set(&pool, "search.backend", &serde_json::json!("searxng"))
            .await
            .unwrap();
        let http = reqwest::Client::new();
        assert!(matches!(
            resolve_search_provider(&pool, http).await,
            Err(SearchError::NotConfigured)
        ));
    }

    #[tokio::test]
    async fn resolve_searxng_builds_provider() {
        let pool = crate::db::init_test_pool().await;
        settings::set(&pool, "search.backend", &serde_json::json!("searxng"))
            .await
            .unwrap();
        settings::set(
            &pool,
            "search.searxng_url",
            &serde_json::json!("http://localhost:8080"),
        )
        .await
        .unwrap();
        let http = reqwest::Client::new();
        let provider = resolve_search_provider(&pool, http).await.unwrap();
        assert_eq!(provider.name(), "searxng");
    }
}
