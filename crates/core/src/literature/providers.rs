//! Literature search providers: OpenAlex, Crossref and Semantic Scholar.
//! Each implements [`LiteratureProvider`] independently, so one provider
//! failing (timeout, rate limit, outage) never fails the whole search -
//! see `merge::search_all`, which calls all of them concurrently and
//! collects errors per provider instead of bailing out.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;

use super::types::{normalize_doi, LitAuthor, LitKind, LitRecord};

pub const DEFAULT_OPENALEX_BASE: &str = "https://api.openalex.org";
pub const DEFAULT_CROSSREF_BASE: &str = "https://api.crossref.org";
pub const DEFAULT_SEMANTIC_SCHOLAR_BASE: &str = "https://api.semanticscholar.org";

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Response size ceiling for a provider's JSON body; none of these APIs
/// has any legitimate reason to answer a single search with more than
/// this.
pub const MAX_RESPONSE_BYTES: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, thiserror::Error)]
pub enum LitError {
    #[error("Anfrage hat zu lange gedauert")]
    Timeout,
    #[error("zu viele Anfragen (gedrosselt)")]
    RateLimited,
    #[error("Dienst antwortete mit Fehler: {0}")]
    Upstream(String),
    #[error("Netzwerkfehler: {0}")]
    Network(String),
    #[error("Antwort war zu groß")]
    TooLarge,
    #[error("Antwort konnte nicht gelesen werden: {0}")]
    Parse(String),
}

/// A backend that can turn a free-text query into literature hits.
#[async_trait]
pub trait LiteratureProvider: Send + Sync {
    fn name(&self) -> &'static str;
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<LitRecord>, LitError>;
}

/// Builds the shared HTTP client every provider (and Unpaywall) uses:
/// fixed timeout, a User-Agent that carries no personal data.
pub fn build_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .user_agent(crate::llm::http_client::user_agent())
        .build()
        .expect("static client config is always valid")
}

fn map_reqwest_error(err: reqwest::Error) -> LitError {
    if err.is_timeout() {
        LitError::Timeout
    } else {
        LitError::Network(err.to_string())
    }
}

/// Reads a response body capped at `MAX_RESPONSE_BYTES`, checking the
/// status first so a 429/5xx becomes the matching `LitError` instead of
/// a parse failure further down.
async fn read_capped_json(resp: reqwest::Response) -> Result<bytes::Bytes, LitError> {
    let status = resp.status();
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(LitError::RateLimited);
    }
    if !status.is_success() {
        return Err(LitError::Upstream(format!("status {status}")));
    }
    if let Some(len) = resp.content_length() {
        if len as usize > MAX_RESPONSE_BYTES {
            return Err(LitError::TooLarge);
        }
    }
    let bytes = resp.bytes().await.map_err(map_reqwest_error)?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(LitError::TooLarge);
    }
    Ok(bytes)
}

fn parse_json<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, LitError> {
    serde_json::from_slice(bytes).map_err(|e| LitError::Parse(e.to_string()))
}

// --- OpenAlex ----------------------------------------------------------

pub struct OpenAlexProvider {
    pub base_url: String,
    pub http: reqwest::Client,
    pub contact_email: Option<String>,
}

impl OpenAlexProvider {
    pub fn new(http: reqwest::Client, base_url: String, contact_email: Option<String>) -> Self {
        Self {
            base_url,
            http,
            contact_email,
        }
    }
}

#[derive(Debug, Deserialize, Default)]
struct OpenAlexResponse {
    #[serde(default)]
    results: Vec<OpenAlexWork>,
}

#[derive(Debug, Deserialize, Default)]
struct OpenAlexWork {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    doi: Option<String>,
    #[serde(default)]
    publication_year: Option<i32>,
    #[serde(default)]
    r#type: Option<String>,
    #[serde(default)]
    cited_by_count: Option<u32>,
    #[serde(default)]
    authorships: Vec<OpenAlexAuthorship>,
    #[serde(default)]
    primary_location: Option<OpenAlexLocation>,
    #[serde(default)]
    best_oa_location: Option<OpenAlexLocation>,
    #[serde(default)]
    biblio: Option<OpenAlexBiblio>,
    #[serde(default)]
    abstract_inverted_index: Option<BTreeMap<String, Vec<u32>>>,
}

#[derive(Debug, Deserialize, Default)]
struct OpenAlexAuthorship {
    #[serde(default)]
    author: Option<OpenAlexAuthor>,
}

#[derive(Debug, Deserialize, Default)]
struct OpenAlexAuthor {
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct OpenAlexLocation {
    #[serde(default)]
    pdf_url: Option<String>,
    #[serde(default)]
    landing_page_url: Option<String>,
    #[serde(default)]
    source: Option<OpenAlexSource>,
}

#[derive(Debug, Deserialize, Default)]
struct OpenAlexSource {
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct OpenAlexBiblio {
    #[serde(default)]
    volume: Option<String>,
    #[serde(default)]
    issue: Option<String>,
    #[serde(default)]
    first_page: Option<String>,
    #[serde(default)]
    last_page: Option<String>,
}

fn reconstruct_abstract(inverted: &BTreeMap<String, Vec<u32>>) -> Option<String> {
    if inverted.is_empty() {
        return None;
    }
    let mut positions: Vec<(u32, &str)> = Vec::new();
    for (word, idxs) in inverted {
        for &i in idxs {
            positions.push((i, word.as_str()));
        }
    }
    positions.sort_by_key(|(i, _)| *i);
    let text = positions
        .into_iter()
        .map(|(_, w)| w)
        .collect::<Vec<_>>()
        .join(" ");
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

fn openalex_kind(raw: Option<&str>) -> LitKind {
    match raw.unwrap_or("") {
        "article" | "journal-article" => LitKind::Article,
        "book" | "monograph" => LitKind::Book,
        "book-chapter" => LitKind::Chapter,
        "dissertation" => LitKind::Thesis,
        "report" => LitKind::Report,
        "preprint" => LitKind::Preprint,
        _ => LitKind::Other,
    }
}

fn pages_from_biblio(biblio: &OpenAlexBiblio) -> Option<String> {
    match (&biblio.first_page, &biblio.last_page) {
        (Some(from), Some(to)) if from != to => Some(format!("{from}-{to}")),
        (Some(from), _) => Some(from.clone()),
        (None, Some(to)) => Some(to.clone()),
        (None, None) => None,
    }
}

impl From<OpenAlexWork> for LitRecord {
    fn from(w: OpenAlexWork) -> Self {
        let title = w.title.or(w.display_name).unwrap_or_default();
        let authors = w
            .authorships
            .into_iter()
            .filter_map(|a| a.author)
            .filter_map(|a| a.display_name)
            .map(|name| LitAuthor {
                family: Some(name),
                given: None,
            })
            .collect();
        let venue = w
            .primary_location
            .as_ref()
            .and_then(|l| l.source.as_ref())
            .and_then(|s| s.display_name.clone());
        let url = w
            .primary_location
            .as_ref()
            .and_then(|l| l.landing_page_url.clone());
        let oa_pdf_url = w.best_oa_location.as_ref().and_then(|l| l.pdf_url.clone());
        let (volume, issue, pages) = w
            .biblio
            .as_ref()
            .map(|b| (b.volume.clone(), b.issue.clone(), pages_from_biblio(b)))
            .unwrap_or((None, None, None));
        let doi = w
            .doi
            .as_deref()
            .map(normalize_doi)
            .filter(|d| !d.is_empty());
        let provider_ids = BTreeMap::new();
        LitRecord {
            title,
            authors,
            year: w.publication_year,
            doi,
            venue,
            volume,
            issue,
            pages,
            publisher: None,
            kind: openalex_kind(w.r#type.as_deref()),
            abstract_text: w
                .abstract_inverted_index
                .as_ref()
                .and_then(reconstruct_abstract),
            url,
            oa_pdf_url,
            cited_by: w.cited_by_count,
            providers: vec!["openalex".to_string()],
            provider_ids,
        }
    }
}

#[async_trait]
impl LiteratureProvider for OpenAlexProvider {
    fn name(&self) -> &'static str {
        "openalex"
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<LitRecord>, LitError> {
        let base = self.base_url.trim_end_matches('/');
        let mut req = self
            .http
            .get(format!("{base}/works"))
            .query(&[("search", query), ("per-page", &limit.to_string())]);
        if let Some(email) = self.contact_email.as_deref().filter(|e| !e.is_empty()) {
            req = req.query(&[("mailto", email)]);
        }
        let resp = req.send().await.map_err(map_reqwest_error)?;
        let bytes = read_capped_json(resp).await?;
        let parsed: OpenAlexResponse = parse_json(&bytes)?;
        Ok(parsed.results.into_iter().map(LitRecord::from).collect())
    }
}

// --- Crossref ------------------------------------------------------------

pub struct CrossrefProvider {
    pub base_url: String,
    pub http: reqwest::Client,
    pub contact_email: Option<String>,
}

impl CrossrefProvider {
    pub fn new(http: reqwest::Client, base_url: String, contact_email: Option<String>) -> Self {
        Self {
            base_url,
            http,
            contact_email,
        }
    }
}

#[derive(Debug, Deserialize, Default)]
struct CrossrefResponse {
    #[serde(default)]
    message: CrossrefMessage,
}

#[derive(Debug, Deserialize, Default)]
struct CrossrefMessage {
    #[serde(default)]
    items: Vec<CrossrefItem>,
}

#[derive(Debug, Deserialize, Default)]
struct CrossrefItem {
    #[serde(rename = "DOI", default)]
    doi: Option<String>,
    #[serde(default)]
    title: Vec<String>,
    #[serde(default)]
    author: Vec<CrossrefAuthor>,
    #[serde(default)]
    published: Option<CrossrefDateParts>,
    #[serde(default)]
    issued: Option<CrossrefDateParts>,
    #[serde(rename = "container-title", default)]
    container_title: Vec<String>,
    #[serde(default)]
    volume: Option<String>,
    #[serde(default)]
    issue: Option<String>,
    #[serde(default)]
    page: Option<String>,
    #[serde(default)]
    publisher: Option<String>,
    #[serde(default)]
    r#type: Option<String>,
    #[serde(rename = "abstract", default)]
    abstract_text: Option<String>,
    #[serde(rename = "is-referenced-by-count", default)]
    is_referenced_by_count: Option<u32>,
    #[serde(rename = "URL", default)]
    url: Option<String>,
    #[serde(default)]
    link: Vec<CrossrefLink>,
}

#[derive(Debug, Deserialize, Default)]
struct CrossrefAuthor {
    #[serde(default)]
    family: Option<String>,
    #[serde(default)]
    given: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct CrossrefDateParts {
    // Crossref can send `"date-parts": [[null]]` for an item with no
    // known date at all, rather than omitting the field; `Option<i32>`
    // tolerates that instead of failing the whole response's
    // deserialization.
    #[serde(rename = "date-parts", default)]
    date_parts: Vec<Vec<Option<i32>>>,
}

#[derive(Debug, Deserialize, Default)]
struct CrossrefLink {
    #[serde(rename = "URL", default)]
    url: Option<String>,
    #[serde(rename = "content-type", default)]
    content_type: Option<String>,
}

fn crossref_year(item: &CrossrefItem) -> Option<i32> {
    item.published
        .as_ref()
        .or(item.issued.as_ref())
        .and_then(|d| {
            // The first non-null first element across all `date-parts`
            // entries; usually there's only one, but this tolerates
            // `[[null]]` with a usable fallback date in a later entry.
            d.date_parts
                .iter()
                .find_map(|parts| parts.first().copied().flatten())
        })
}

fn crossref_kind(raw: Option<&str>) -> LitKind {
    match raw.unwrap_or("") {
        "journal-article" | "proceedings-article" => LitKind::Article,
        "book" | "monograph" => LitKind::Book,
        "book-chapter" => LitKind::Chapter,
        "dissertation" => LitKind::Thesis,
        "report" | "report-series" => LitKind::Report,
        "posted-content" => LitKind::Preprint,
        _ => LitKind::Other,
    }
}

/// Crossref abstracts are JATS-ish XML; this keeps the text and drops the
/// tags rather than pulling in a full XML parser for it.
fn strip_jats_tags(raw: &str) -> String {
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
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn crossref_oa_pdf_url(item: &CrossrefItem) -> Option<String> {
    item.link
        .iter()
        .find(|l| {
            l.content_type
                .as_deref()
                .map(|ct| ct.to_ascii_lowercase().contains("pdf"))
                .unwrap_or(false)
        })
        .and_then(|l| l.url.clone())
}

impl From<CrossrefItem> for LitRecord {
    fn from(item: CrossrefItem) -> Self {
        let year = crossref_year(&item);
        let kind = crossref_kind(item.r#type.as_deref());
        let oa_pdf_url = crossref_oa_pdf_url(&item);
        let authors = item
            .author
            .into_iter()
            .filter(|a| a.family.is_some() || a.given.is_some())
            .map(|a| LitAuthor {
                family: a.family,
                given: a.given,
            })
            .collect();
        LitRecord {
            title: item.title.into_iter().next().unwrap_or_default(),
            authors,
            year,
            doi: item
                .doi
                .as_deref()
                .map(normalize_doi)
                .filter(|d| !d.is_empty()),
            venue: item.container_title.into_iter().next(),
            volume: item.volume,
            issue: item.issue,
            pages: item.page,
            publisher: item.publisher,
            kind,
            abstract_text: item.abstract_text.as_deref().map(strip_jats_tags),
            url: item.url,
            oa_pdf_url,
            cited_by: item.is_referenced_by_count,
            providers: vec!["crossref".to_string()],
            provider_ids: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Deserialize, Default)]
struct CrossrefWorkResponse {
    #[serde(default)]
    message: Option<CrossrefItem>,
}

/// Looks `doi` up directly (`GET /works/{doi}`), for when the caller
/// already has a DOI and wants its metadata rather than running a text
/// search - used by `fetch_open_access_pdf`.
pub async fn crossref_lookup_doi(
    http: &reqwest::Client,
    base_url: &str,
    doi: &str,
) -> Result<Option<LitRecord>, LitError> {
    let base = base_url.trim_end_matches('/');
    let resp = http
        .get(format!("{base}/works/{doi}"))
        .send()
        .await
        .map_err(map_reqwest_error)?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let bytes = read_capped_json(resp).await?;
    let parsed: CrossrefWorkResponse = parse_json(&bytes)?;
    Ok(parsed.message.map(LitRecord::from))
}

#[async_trait]
impl LiteratureProvider for CrossrefProvider {
    fn name(&self) -> &'static str {
        "crossref"
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<LitRecord>, LitError> {
        let base = self.base_url.trim_end_matches('/');
        let mut req = self
            .http
            .get(format!("{base}/works"))
            .query(&[("query", query), ("rows", &limit.to_string())]);
        if let Some(email) = self.contact_email.as_deref().filter(|e| !e.is_empty()) {
            req = req.query(&[("mailto", email)]);
        }
        let resp = req.send().await.map_err(map_reqwest_error)?;
        let bytes = read_capped_json(resp).await?;
        let parsed: CrossrefResponse = parse_json(&bytes)?;
        Ok(parsed
            .message
            .items
            .into_iter()
            .map(LitRecord::from)
            .collect())
    }
}

// --- Semantic Scholar ------------------------------------------------------

pub struct SemanticScholarProvider {
    pub base_url: String,
    pub http: reqwest::Client,
}

impl SemanticScholarProvider {
    pub fn new(http: reqwest::Client, base_url: String) -> Self {
        Self { base_url, http }
    }
}

const SEMANTIC_SCHOLAR_FIELDS: &str =
    "title,authors,year,externalIds,venue,abstract,openAccessPdf,citationCount,publicationTypes";

#[derive(Debug, Deserialize, Default)]
struct SemanticScholarResponse {
    #[serde(default)]
    data: Vec<SemanticScholarPaper>,
}

#[derive(Debug, Deserialize, Default)]
struct SemanticScholarPaper {
    #[serde(default, rename = "paperId")]
    paper_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    authors: Vec<SemanticScholarAuthor>,
    #[serde(default)]
    year: Option<i32>,
    #[serde(default, rename = "externalIds")]
    external_ids: Option<SemanticScholarExternalIds>,
    #[serde(default)]
    venue: Option<String>,
    #[serde(default)]
    r#abstract: Option<String>,
    #[serde(default, rename = "openAccessPdf")]
    open_access_pdf: Option<SemanticScholarOaPdf>,
    #[serde(default, rename = "citationCount")]
    citation_count: Option<u32>,
    #[serde(default, rename = "publicationTypes")]
    publication_types: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, Default)]
struct SemanticScholarAuthor {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct SemanticScholarExternalIds {
    #[serde(rename = "DOI", default)]
    doi: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct SemanticScholarOaPdf {
    #[serde(default)]
    url: Option<String>,
}

fn semantic_scholar_kind(types: Option<&[String]>) -> LitKind {
    let Some(types) = types else {
        return LitKind::Other;
    };
    if types.iter().any(|t| t == "BookSection") {
        LitKind::Chapter
    } else if types.iter().any(|t| t == "Book") {
        LitKind::Book
    } else if types
        .iter()
        .any(|t| t == "JournalArticle" || t == "Conference" || t == "Review")
    {
        LitKind::Article
    } else {
        LitKind::Other
    }
}

impl From<SemanticScholarPaper> for LitRecord {
    fn from(p: SemanticScholarPaper) -> Self {
        let authors = p
            .authors
            .into_iter()
            .filter_map(|a| a.name)
            .map(|name| LitAuthor {
                family: Some(name),
                given: None,
            })
            .collect();
        let doi = p
            .external_ids
            .and_then(|e| e.doi)
            .as_deref()
            .map(normalize_doi)
            .filter(|d| !d.is_empty());
        let url = p
            .paper_id
            .as_ref()
            .map(|id| format!("https://www.semanticscholar.org/paper/{id}"));
        let mut provider_ids = BTreeMap::new();
        if let Some(id) = p.paper_id {
            provider_ids.insert("semantic_scholar".to_string(), id);
        }
        LitRecord {
            title: p.title.unwrap_or_default(),
            authors,
            year: p.year,
            doi,
            venue: p.venue,
            volume: None,
            issue: None,
            pages: None,
            publisher: None,
            kind: semantic_scholar_kind(p.publication_types.as_deref()),
            abstract_text: p.r#abstract,
            url,
            oa_pdf_url: p.open_access_pdf.and_then(|o| o.url),
            cited_by: p.citation_count,
            providers: vec!["semantic_scholar".to_string()],
            provider_ids,
        }
    }
}

#[async_trait]
impl LiteratureProvider for SemanticScholarProvider {
    fn name(&self) -> &'static str {
        "semantic_scholar"
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<LitRecord>, LitError> {
        let base = self.base_url.trim_end_matches('/');
        let resp = self
            .http
            .get(format!("{base}/graph/v1/paper/search"))
            .query(&[
                ("query", query),
                ("limit", &limit.to_string()),
                ("fields", SEMANTIC_SCHOLAR_FIELDS),
            ])
            .send()
            .await
            .map_err(map_reqwest_error)?;
        let bytes = read_capped_json(resp).await?;
        let parsed: SemanticScholarResponse = parse_json(&bytes)?;
        Ok(parsed.data.into_iter().map(LitRecord::from).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openalex_work_maps_fields_and_reconstructs_abstract() {
        let json = r#"{
            "title": "Urban Heat Islands",
            "doi": "https://doi.org/10.1/abc",
            "publication_year": 2020,
            "type": "article",
            "cited_by_count": 12,
            "authorships": [{"author": {"display_name": "Jane Doe"}}],
            "primary_location": {"landing_page_url": "https://example.org/p", "source": {"display_name": "Journal of Cities"}},
            "best_oa_location": {"pdf_url": "https://example.org/p.pdf"},
            "biblio": {"volume": "3", "issue": "1", "first_page": "10", "last_page": "20"},
            "abstract_inverted_index": {"Cities": [0], "are": [1], "warm": [2]}
        }"#;
        let work: OpenAlexWork = serde_json::from_str(json).unwrap();
        let rec: LitRecord = work.into();
        assert_eq!(rec.title, "Urban Heat Islands");
        assert_eq!(rec.doi.as_deref(), Some("10.1/abc"));
        assert_eq!(rec.year, Some(2020));
        assert_eq!(rec.kind, LitKind::Article);
        assert_eq!(rec.cited_by, Some(12));
        assert_eq!(rec.venue.as_deref(), Some("Journal of Cities"));
        assert_eq!(rec.url.as_deref(), Some("https://example.org/p"));
        assert_eq!(rec.oa_pdf_url.as_deref(), Some("https://example.org/p.pdf"));
        assert_eq!(rec.volume.as_deref(), Some("3"));
        assert_eq!(rec.pages.as_deref(), Some("10-20"));
        assert_eq!(rec.abstract_text.as_deref(), Some("Cities are warm"));
        assert_eq!(rec.authors[0].family.as_deref(), Some("Jane Doe"));
    }

    #[test]
    fn crossref_item_maps_fields_and_strips_jats_abstract() {
        let json = r#"{
            "DOI": "10.1/xyz",
            "title": ["Measuring Climate"],
            "author": [{"family": "Smith", "given": "Alice"}],
            "published": {"date-parts": [[2019, 5]]},
            "container-title": ["Climate Journal"],
            "volume": "7",
            "issue": "2",
            "page": "1-9",
            "publisher": "Big Press",
            "type": "journal-article",
            "abstract": "<jats:p>Climate is complex.</jats:p>",
            "is-referenced-by-count": 4,
            "URL": "https://doi.org/10.1/xyz",
            "link": [{"URL": "https://example.org/x.pdf", "content-type": "application/pdf"}]
        }"#;
        let item: CrossrefItem = serde_json::from_str(json).unwrap();
        let rec: LitRecord = item.into();
        assert_eq!(rec.title, "Measuring Climate");
        assert_eq!(rec.doi.as_deref(), Some("10.1/xyz"));
        assert_eq!(rec.year, Some(2019));
        assert_eq!(rec.kind, LitKind::Article);
        assert_eq!(rec.authors[0].family.as_deref(), Some("Smith"));
        assert_eq!(rec.abstract_text.as_deref(), Some("Climate is complex."));
        assert_eq!(rec.oa_pdf_url.as_deref(), Some("https://example.org/x.pdf"));
    }

    /// Crossref sometimes sends `"date-parts": [[null]]` (an item with no
    /// known publication date at all) instead of omitting the field;
    /// deserializing `date-parts` as `i32` rejects that outright with
    /// `invalid type: null, expected i32` and aborts the whole response.
    #[test]
    fn crossref_item_with_a_null_date_part_still_parses_with_no_year() {
        let json = r#"{
            "DOI": "10.1/null-date",
            "title": ["Unbekanntes Datum"],
            "author": [{"family": "Smith", "given": "Alice"}],
            "issued": {"date-parts": [[null]]},
            "type": "journal-article"
        }"#;
        let item: CrossrefItem = serde_json::from_str(json).unwrap();
        let rec: LitRecord = item.into();
        assert_eq!(rec.title, "Unbekanntes Datum");
        assert_eq!(rec.year, None);
    }

    #[test]
    fn semantic_scholar_paper_maps_fields() {
        let json = r#"{
            "paperId": "abc123",
            "title": "Deep Learning for Climate",
            "authors": [{"name": "Bob Lee"}],
            "year": 2021,
            "externalIds": {"DOI": "10.2/deep"},
            "venue": "NeurIPS",
            "abstract": "We study deep learning.",
            "openAccessPdf": {"url": "https://example.org/dl.pdf"},
            "citationCount": 33,
            "publicationTypes": ["JournalArticle"]
        }"#;
        let paper: SemanticScholarPaper = serde_json::from_str(json).unwrap();
        let rec: LitRecord = paper.into();
        assert_eq!(rec.title, "Deep Learning for Climate");
        assert_eq!(rec.doi.as_deref(), Some("10.2/deep"));
        assert_eq!(rec.kind, LitKind::Article);
        assert_eq!(
            rec.oa_pdf_url.as_deref(),
            Some("https://example.org/dl.pdf")
        );
        assert_eq!(
            rec.url.as_deref(),
            Some("https://www.semanticscholar.org/paper/abc123")
        );
        assert_eq!(rec.authors[0].family.as_deref(), Some("Bob Lee"));
    }
}
