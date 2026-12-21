//! Fetches the law index and individual laws from
//! `gesetze-im-internet.de` (or, in tests, a wiremock stand-in).

use std::io::Read;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;

use super::parse::{parse_law_xml, ParseError};
use super::types::{LawDocument, LawIndexEntry};

pub const DEFAULT_BASE_URL: &str = "https://www.gesetze-im-internet.de";

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_INDEX_BYTES: usize = 8 * 1024 * 1024;
const MAX_ZIP_BYTES: usize = 20 * 1024 * 1024;
const MAX_XML_BYTES: usize = 60 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("nur https wird für die Gesetzesdatenbank unterstützt")]
    InvalidBaseUrl,
    #[error("Netzwerkfehler: {0}")]
    Network(String),
    #[error("die Antwort ist zu groß")]
    TooLarge,
    #[error("der Abruf hat zu lange gedauert")]
    Timeout,
    #[error("unerwarteter Status beim Abruf des Gesetzesverzeichnisses: {0}")]
    Status(u16),
    #[error("Gesetzesverzeichnis konnte nicht gelesen werden: {0}")]
    Xml(String),
}

#[derive(Debug, thiserror::Error)]
pub enum FetchLawError {
    #[error("ungültiger Gesetzes-Slug")]
    InvalidSlug,
    #[error("nur https wird für die Gesetzesdatenbank unterstützt")]
    InvalidBaseUrl,
    #[error("Netzwerkfehler: {0}")]
    Network(String),
    #[error("die Antwort ist zu groß")]
    TooLarge,
    #[error("der Abruf hat zu lange gedauert")]
    Timeout,
    #[error("dieses Gesetz wurde nicht gefunden")]
    NotFound,
    #[error("unerwarteter Status beim Abruf des Gesetzes: {0}")]
    Status(u16),
    #[error("die Antwort war kein lesbares ZIP-Archiv: {0}")]
    Zip(String),
    #[error("das ZIP-Archiv enthielt keine XML-Datei")]
    NoXmlEntry,
    #[error("Gesetzestext war keine gültige UTF-8-Datei")]
    InvalidEncoding,
    #[error(transparent)]
    Parse(#[from] ParseError),
}

/// Validates a law slug: the path segment gesetze-im-internet.de uses for
/// both `xml.zip` and the human-readable pages (e.g. `ustg_1980`).
pub fn is_valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 80
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn validate_base_url(base_url: &str) -> bool {
    base_url.starts_with("https://")
        || base_url.starts_with("http://127.0.0.1")
        || base_url.starts_with("http://localhost")
}

/// Index and document lookup against the gesetze-im-internet.de
/// provider, kept as a trait so tests can swap in a fake instead of
/// hitting the network.
#[async_trait]
pub trait LawProvider: Send + Sync {
    async fn index(&self) -> Result<Vec<LawIndexEntry>, IndexError>;
    async fn fetch(&self, slug: &str) -> Result<LawDocument, FetchLawError>;
}

/// The real provider, talking to `base_url` (gesetze-im-internet.de in
/// production, a local wiremock server in tests).
pub struct GiiLawProvider {
    pub base_url: String,
    client: reqwest::Client,
}

impl Default for GiiLawProvider {
    fn default() -> Self {
        Self::new(DEFAULT_BASE_URL.to_string())
    }
}

impl GiiLawProvider {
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
}

async fn get_capped(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, GetError> {
    let resp = client.get(url).send().await.map_err(map_reqwest_err)?;
    let status = resp.status();
    if !status.is_success() {
        return Err(GetError::Status(status.as_u16()));
    }
    let mut buf = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(map_reqwest_err)?;
        buf.extend_from_slice(&chunk);
        if buf.len() > max_bytes {
            return Err(GetError::TooLarge);
        }
    }
    Ok(buf)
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

impl From<GetError> for IndexError {
    fn from(e: GetError) -> Self {
        match e {
            GetError::Network(m) => IndexError::Network(m),
            GetError::Timeout => IndexError::Timeout,
            GetError::TooLarge => IndexError::TooLarge,
            GetError::Status(s) => IndexError::Status(s),
        }
    }
}

impl From<GetError> for FetchLawError {
    fn from(e: GetError) -> Self {
        match e {
            GetError::Network(m) => FetchLawError::Network(m),
            GetError::Timeout => FetchLawError::Timeout,
            GetError::TooLarge => FetchLawError::TooLarge,
            GetError::Status(404) => FetchLawError::NotFound,
            GetError::Status(s) => FetchLawError::Status(s),
        }
    }
}

/// Parses the `gii-toc.xml` index document into its entries. The slug is
/// the last non-empty path segment of each item's `<link>`.
fn parse_index_xml(xml: &str) -> Result<Vec<LawIndexEntry>, IndexError> {
    // The published index starts with a DOCTYPE, which roxmltree rejects
    // unless told otherwise (it never resolves external entities).
    let opts = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(xml, opts)
        .map_err(|e| IndexError::Xml(e.to_string()))?;
    let mut entries = Vec::new();
    for item in doc.descendants().filter(|n| n.has_tag_name("item")) {
        let title = item
            .children()
            .find(|n| n.has_tag_name("title"))
            .and_then(|n| n.text())
            .map(str::trim)
            .unwrap_or_default();
        let link = item
            .children()
            .find(|n| n.has_tag_name("link"))
            .and_then(|n| n.text())
            .unwrap_or_default();
        if title.is_empty() || link.is_empty() {
            continue;
        }
        let Some(slug) = slug_from_link(link) else {
            continue;
        };
        entries.push(LawIndexEntry {
            slug,
            title: title.to_string(),
        });
    }
    Ok(entries)
}

/// Extracts the slug from a link like
/// `http://www.gesetze-im-internet.de/ustg_1980/xml.zip`: the path
/// segment right before the final `xml.zip` component.
fn slug_from_link(link: &str) -> Option<String> {
    let path = link.split('?').next().unwrap_or(link);
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let pos = segments.len().checked_sub(2)?;
    let slug = segments.get(pos)?;
    if is_valid_slug(slug) {
        Some(slug.to_string())
    } else {
        None
    }
}

#[async_trait]
impl LawProvider for GiiLawProvider {
    async fn index(&self) -> Result<Vec<LawIndexEntry>, IndexError> {
        if !validate_base_url(&self.base_url) {
            return Err(IndexError::InvalidBaseUrl);
        }
        let url = format!("{}/gii-toc.xml", self.base_url.trim_end_matches('/'));
        let bytes = get_capped(&self.client, &url, MAX_INDEX_BYTES).await?;
        let xml = String::from_utf8_lossy(&bytes);
        parse_index_xml(&xml)
    }

    async fn fetch(&self, slug: &str) -> Result<LawDocument, FetchLawError> {
        if !is_valid_slug(slug) {
            return Err(FetchLawError::InvalidSlug);
        }
        if !validate_base_url(&self.base_url) {
            return Err(FetchLawError::InvalidBaseUrl);
        }
        let url = format!("{}/{}/xml.zip", self.base_url.trim_end_matches('/'), slug);
        let zip_bytes = get_capped(&self.client, &url, MAX_ZIP_BYTES).await?;

        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes))
            .map_err(|e| FetchLawError::Zip(e.to_string()))?;
        let xml_index = (0..archive.len()).find(|&i| {
            archive
                .name_for_index(i)
                .and_then(|r| r.ok())
                .is_some_and(|name| name.to_ascii_lowercase().ends_with(".xml"))
        });
        let Some(xml_index) = xml_index else {
            return Err(FetchLawError::NoXmlEntry);
        };
        let mut entry = archive
            .by_index(xml_index)
            .map_err(|e| FetchLawError::Zip(e.to_string()))?;
        let mut buf = Vec::new();
        let mut limited = (&mut entry).take((MAX_XML_BYTES + 1) as u64);
        limited
            .read_to_end(&mut buf)
            .map_err(|e| FetchLawError::Zip(e.to_string()))?;
        if buf.len() > MAX_XML_BYTES {
            return Err(FetchLawError::TooLarge);
        }
        let xml = String::from_utf8(buf).map_err(|_| FetchLawError::InvalidEncoding)?;

        Ok(parse_law_xml(&xml, slug)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_slugs_accept_the_documented_shape() {
        assert!(is_valid_slug("ustg_1980"));
        assert!(is_valid_slug("bgb"));
        assert!(is_valid_slug("a-b_1"));
    }

    #[test]
    fn invalid_slugs_are_rejected() {
        assert!(!is_valid_slug(""));
        assert!(!is_valid_slug("UStG"));
        assert!(!is_valid_slug("../etc/passwd"));
        assert!(!is_valid_slug("has space"));
        assert!(!is_valid_slug(&"a".repeat(81)));
    }

    #[test]
    fn validate_base_url_requires_https_except_for_local_test_hosts() {
        assert!(validate_base_url("https://www.gesetze-im-internet.de"));
        assert!(validate_base_url("http://127.0.0.1:12345"));
        assert!(validate_base_url("http://localhost:12345"));
        assert!(!validate_base_url("http://www.gesetze-im-internet.de"));
        assert!(!validate_base_url("http://evil.example.com"));
    }

    #[test]
    fn slug_from_link_extracts_the_path_segment_before_xml_zip() {
        assert_eq!(
            slug_from_link("http://www.gesetze-im-internet.de/ustg_1980/xml.zip"),
            Some("ustg_1980".to_string())
        );
        assert_eq!(slug_from_link("http://www.gesetze-im-internet.de/"), None);
    }

    #[test]
    fn parse_index_xml_accepts_the_published_doctype() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8" ?><!DOCTYPE items SYSTEM "http://www.gesetze-im-internet.de/dtd/1.0/gii-toc.dtd">
<items>
<item>
<title>Umsatzsteuergesetz</title>
<link>http://www.gesetze-im-internet.de/ustg_1980/xml.zip</link>
</item>
</items>"#;
        let entries = parse_index_xml(xml).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].slug, "ustg_1980");
    }

    #[test]
    fn parse_index_xml_reads_title_and_slug_per_item() {
        let xml = r#"<items>
            <item><title>Umsatzsteuergesetz</title><link>http://www.gesetze-im-internet.de/ustg_1980/xml.zip</link></item>
            <item><title>Bürgerliches Gesetzbuch</title><link>http://www.gesetze-im-internet.de/bgb/xml.zip</link></item>
        </items>"#;
        let entries = parse_index_xml(xml).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].slug, "ustg_1980");
        assert_eq!(entries[0].title, "Umsatzsteuergesetz");
        assert_eq!(entries[1].slug, "bgb");
    }

    #[tokio::test]
    async fn fetch_rejects_an_invalid_slug_without_making_a_request() {
        let provider = GiiLawProvider::new("http://127.0.0.1:1".to_string());
        let err = provider.fetch("../etc/passwd").await.unwrap_err();
        assert!(matches!(err, FetchLawError::InvalidSlug));
    }
}
