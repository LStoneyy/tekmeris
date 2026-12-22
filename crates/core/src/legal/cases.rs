//! A small client for the Open Legal Data case law API: search, fetch
//! one decision's full text, and (via the `legal_get_case` tool) store it
//! as a citable source the same way a web page becomes one.

use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::Deserialize;

/// The public instance this client talks to by default; injectable for
/// tests (a local wiremock server) and, in principle, a self-hosted
/// instance.
pub const DEFAULT_BASE_URL: &str = "https://de.openlegaldata.io";

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum CaseLawError {
    #[error("Netzwerkfehler: {0}")]
    Network(String),
    #[error("die Antwort ist zu groß")]
    TooLarge,
    #[error("der Abruf hat zu lange gedauert")]
    Timeout,
    #[error("Diese Entscheidung wurde nicht gefunden.")]
    NotFound,
    #[error("Ungültige Kennung für ein Urteil.")]
    InvalidId,
    #[error("unerwarteter Status bei der Rechtsprechungssuche: {0}")]
    Status(u16),
    #[error("Antwort der Rechtsprechungssuche konnte nicht gelesen werden: {0}")]
    Parse(String),
}

/// One search hit, with its snippets already stripped of `<em>` tags and
/// decoded entities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseHit {
    pub id: String,
    pub court: String,
    pub date: Option<String>,
    pub decision_type: Option<String>,
    pub snippets: Vec<String>,
    /// The public, human-readable page for this decision.
    pub url: String,
}

/// A full decision, with its HTML content already converted to text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseDocument {
    pub id: String,
    pub slug: String,
    pub court_name: String,
    pub file_number: Option<String>,
    pub date: Option<String>,
    pub decision_type: Option<String>,
    pub ecli: Option<String>,
    pub text: String,
    /// The public, human-readable page for this decision.
    pub url: String,
}

/// A backend that can search and fetch court decisions.
#[async_trait]
pub trait CaseLawProvider: Send + Sync {
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<CaseHit>, CaseLawError>;
    async fn get(&self, id: &str) -> Result<CaseDocument, CaseLawError>;
}

/// The real provider, talking to `base_url` (`de.openlegaldata.io` in
/// production, a local wiremock server in tests). No API key is needed.
pub struct OpenLegalDataProvider {
    pub base_url: String,
    client: reqwest::Client,
}

impl Default for OpenLegalDataProvider {
    fn default() -> Self {
        Self::new(DEFAULT_BASE_URL.to_string())
    }
}

impl OpenLegalDataProvider {
    pub fn new(base_url: String) -> Self {
        Self {
            base_url,
            client: reqwest::Client::builder()
                .user_agent(crate::llm::http_client::user_agent())
                .timeout(TIMEOUT)
                .build()
                .unwrap_or_default(),
        }
    }

    /// The public, human-readable page for a decision identified by
    /// `slug`.
    fn public_url(&self, slug: &str) -> String {
        format!("{}/case/{}/", self.base_url.trim_end_matches('/'), slug)
    }
}

enum GetError {
    Network(String),
    Timeout,
    TooLarge,
    Status(u16),
}

fn map_reqwest_err(e: reqwest::Error) -> GetError {
    if e.is_timeout() {
        GetError::Timeout
    } else {
        GetError::Network(e.to_string())
    }
}

impl From<GetError> for CaseLawError {
    fn from(e: GetError) -> Self {
        match e {
            GetError::Network(m) => CaseLawError::Network(m),
            GetError::Timeout => CaseLawError::Timeout,
            GetError::TooLarge => CaseLawError::TooLarge,
            GetError::Status(404) => CaseLawError::NotFound,
            GetError::Status(s) => CaseLawError::Status(s),
        }
    }
}

async fn get_capped(
    client: &reqwest::Client,
    url: &str,
    query: &[(&str, &str)],
) -> Result<Vec<u8>, GetError> {
    let resp = client
        .get(url)
        .query(query)
        .send()
        .await
        .map_err(map_reqwest_err)?;
    let status = resp.status();
    if !status.is_success() {
        return Err(GetError::Status(status.as_u16()));
    }
    let mut buf = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(map_reqwest_err)?;
        buf.extend_from_slice(&chunk);
        if buf.len() > MAX_RESPONSE_BYTES {
            return Err(GetError::TooLarge);
        }
    }
    Ok(buf)
}

/// The API's case ids are plain decimal numbers; this also caps their
/// length generously. Rejecting anything else before it reaches the URL
/// keeps a crafted id (e.g. containing `/` or `..`) from being able to
/// change which path on the upstream host gets requested.
fn validate_case_id(id: &str) -> Result<(), CaseLawError> {
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(CaseLawError::InvalidId);
    }
    Ok(())
}

/// Turns a JSON number or string id into a plain string, since the API
/// returns the id as a number from search but as a string from the
/// per-case endpoint.
fn id_to_string(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string().trim_matches('"').to_string(),
    }
}

/// Strips `<...>` tags (the search endpoint wraps matches in `<em>`) and
/// decodes the handful of HTML entities that show up in snippets.
fn clean_snippet(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for c in raw.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

#[derive(Debug, Deserialize)]
struct SearchResponseRaw {
    #[serde(default)]
    results: Vec<SearchHitRaw>,
}

#[derive(Debug, Deserialize)]
struct SearchHitRaw {
    id: serde_json::Value,
    #[serde(default)]
    court: Option<String>,
    slug: String,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    decision_type: Option<String>,
    #[serde(default)]
    snippets: Vec<SnippetRaw>,
}

#[derive(Debug, Deserialize)]
struct SnippetRaw {
    text: String,
}

#[derive(Debug, Deserialize)]
struct CaseResponseRaw {
    id: serde_json::Value,
    slug: String,
    court: CourtRaw,
    #[serde(default)]
    file_number: Option<String>,
    #[serde(default)]
    date: Option<String>,
    #[serde(default, rename = "type")]
    decision_type: Option<String>,
    #[serde(default)]
    ecli: Option<String>,
    content: String,
}

#[derive(Debug, Deserialize)]
struct CourtRaw {
    name: String,
}

#[async_trait]
impl CaseLawProvider for OpenLegalDataProvider {
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<CaseHit>, CaseLawError> {
        let url = format!("{}/api/cases/search/", self.base_url.trim_end_matches('/'));
        let bytes = get_capped(&self.client, &url, &[("text", query), ("format", "json")]).await?;
        let parsed: SearchResponseRaw =
            serde_json::from_slice(&bytes).map_err(|e| CaseLawError::Parse(e.to_string()))?;
        Ok(parsed
            .results
            .into_iter()
            .take(limit)
            .map(|hit| CaseHit {
                id: id_to_string(&hit.id),
                court: hit.court.unwrap_or_default(),
                date: hit.date,
                decision_type: hit.decision_type,
                snippets: hit
                    .snippets
                    .iter()
                    .map(|s| clean_snippet(&s.text))
                    .collect(),
                url: self.public_url(&hit.slug),
            })
            .collect())
    }

    async fn get(&self, id: &str) -> Result<CaseDocument, CaseLawError> {
        validate_case_id(id)?;
        let url = format!("{}/api/cases/{}/", self.base_url.trim_end_matches('/'), id);
        let bytes = get_capped(&self.client, &url, &[("format", "json")]).await?;
        let parsed: CaseResponseRaw =
            serde_json::from_slice(&bytes).map_err(|e| CaseLawError::Parse(e.to_string()))?;
        let text = crate::web::fetch::html_to_text(&parsed.content);
        Ok(CaseDocument {
            id: id_to_string(&parsed.id),
            url: self.public_url(&parsed.slug),
            slug: parsed.slug,
            court_name: parsed.court.name,
            file_number: parsed.file_number,
            date: parsed.date,
            decision_type: parsed.decision_type,
            ecli: parsed.ecli,
            text,
        })
    }
}

/// Stores `doc` as a `web` source of `project_id`, exactly the way
/// `web_fetch` stores a page (same storage path, same dedup-by-URL
/// behaviour), then stamps its `case` metadata on afterwards.
pub async fn store_case_document(
    state: &crate::state::AppState,
    project_id: &str,
    doc: &CaseDocument,
) -> Result<crate::db::sources::SourceRecord, crate::web::service::SaveWebSourceError> {
    let title = format!(
        "{}, {} vom {} – {}",
        doc.court_name,
        doc.decision_type.as_deref().unwrap_or("Entscheidung"),
        doc.date.as_deref().unwrap_or("unbekanntem Datum"),
        doc.file_number.as_deref().unwrap_or(&doc.id),
    );
    let page = crate::web::fetch::FetchedPage {
        final_url: doc.url.clone(),
        title: Some(title),
        markdown: doc.text.clone(),
        text_blocks: crate::web::fetch::markdown_to_document(None, &doc.text),
        fetched_at: crate::db::now_rfc3339(),
        content_type: "text/html".to_string(),
    };
    let record = crate::web::service::save_fetched_page(state, project_id, page).await?;

    let meta = serde_json::json!({
        "case": {
            "ecli": doc.ecli,
            "file_number": doc.file_number,
            "court": doc.court_name,
            "date": doc.date,
        }
    });
    if let Ok(meta_str) = serde_json::to_string(&meta) {
        if let Err(err) = crate::db::sources::set_meta(&state.pool, &record.id, &meta_str).await {
            tracing::warn!(error = %err, source_id = %record.id, "failed to set case metadata");
        }
    }
    Ok(crate::db::sources::get(&state.pool, &record.id)
        .await
        .unwrap_or(record))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn search_body() -> serde_json::Value {
        serde_json::json!({
            "count": 237,
            "results": [{
                "id": 208571,
                "court": "FGK",
                "slug": "fg-koln-2012-06-26-3-k-296107",
                "date": "2012-06-26",
                "court_jurisdiction": "Finanzgerichtsbarkeit",
                "decision_type": "Urteil",
                "snippets": [{ "text": "… <em>Kleinunternehmer</em> …", "offset": 13888, "length": 212 }]
            }]
        })
    }

    fn case_body() -> serde_json::Value {
        serde_json::json!({
            "id": "208571",
            "slug": "fg-koln-2012-06-26-3-k-296107",
            "court": { "id": 791, "name": "Finanzgericht Köln", "slug": "fg-koln" },
            "file_number": "3 K 2961/07",
            "date": "2012-06-26",
            "type": "Urteil",
            "ecli": "ECLI:DE:FGK:2012:0626.3K2961.07.00",
            "content": "<h2>Tenor</h2>\n\n<p>Die Klage wird abgewiesen.</p>"
        })
    }

    #[tokio::test]
    async fn search_parses_results_and_strips_em_tags_from_snippets() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/cases/search/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(search_body()))
            .mount(&server)
            .await;

        let provider = OpenLegalDataProvider::new(server.uri());
        let hits = provider.search("Kleinunternehmer", 5).await.unwrap();
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        assert_eq!(hit.id, "208571");
        assert_eq!(hit.court, "FGK");
        assert_eq!(hit.date.as_deref(), Some("2012-06-26"));
        assert_eq!(hit.decision_type.as_deref(), Some("Urteil"));
        assert_eq!(hit.snippets, vec!["… Kleinunternehmer …".to_string()]);
        assert_eq!(
            hit.url,
            format!("{}/case/fg-koln-2012-06-26-3-k-296107/", server.uri())
        );
    }

    #[tokio::test]
    async fn search_respects_the_limit() {
        let mut body = search_body();
        let hit = body["results"][0].clone();
        body["results"] = serde_json::json!([hit.clone(), hit.clone(), hit]);
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/cases/search/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;

        let provider = OpenLegalDataProvider::new(server.uri());
        let hits = provider.search("Kleinunternehmer", 2).await.unwrap();
        assert_eq!(hits.len(), 2);
    }

    #[tokio::test]
    async fn get_parses_the_case_and_converts_html_content_to_text() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/cases/208571/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(case_body()))
            .mount(&server)
            .await;

        let provider = OpenLegalDataProvider::new(server.uri());
        let doc = provider.get("208571").await.unwrap();
        assert_eq!(doc.id, "208571");
        assert_eq!(doc.court_name, "Finanzgericht Köln");
        assert_eq!(doc.file_number.as_deref(), Some("3 K 2961/07"));
        assert_eq!(
            doc.ecli.as_deref(),
            Some("ECLI:DE:FGK:2012:0626.3K2961.07.00")
        );
        assert!(doc.text.contains("Tenor"), "text was: {}", doc.text);
        assert!(doc.text.contains("Die Klage wird abgewiesen."));
        assert!(!doc.text.contains('<'), "text still had tags: {}", doc.text);
        assert_eq!(
            doc.url,
            format!("{}/case/fg-koln-2012-06-26-3-k-296107/", server.uri())
        );
    }

    #[tokio::test]
    async fn get_maps_a_404_to_the_german_not_found_message() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/cases/999999/"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let provider = OpenLegalDataProvider::new(server.uri());
        let err = provider.get("999999").await.unwrap_err();
        assert!(matches!(err, CaseLawError::NotFound));
        assert_eq!(err.to_string(), "Diese Entscheidung wurde nicht gefunden.");
    }

    #[tokio::test]
    async fn get_rejects_invalid_ids_without_making_a_request() {
        let server = MockServer::start().await;
        // No mock is registered at all: if validation let any of these
        // through, wiremock would panic on the unexpected request.
        let provider = OpenLegalDataProvider::new(server.uri());

        for bad_id in ["../laws", "12/34", "12?x=1", "", &"1".repeat(21)] {
            let err = provider.get(bad_id).await.unwrap_err();
            assert!(
                matches!(err, CaseLawError::InvalidId),
                "id {bad_id:?} should be rejected, got {err:?}"
            );
            assert_eq!(err.to_string(), "Ungültige Kennung für ein Urteil.");
        }
    }

    #[tokio::test]
    async fn get_caps_an_oversized_response() {
        let server = MockServer::start().await;
        let huge = "x".repeat(MAX_RESPONSE_BYTES + 1024);
        let body = format!(r#"{{"id":"1","slug":"s","court":{{"name":"n"}},"content":"{huge}"}}"#);
        Mock::given(method("GET"))
            .and(path("/api/cases/1/"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "application/json"))
            .mount(&server)
            .await;

        let provider = OpenLegalDataProvider::new(server.uri());
        let err = provider.get("1").await.unwrap_err();
        assert!(matches!(err, CaseLawError::TooLarge));
    }
}
