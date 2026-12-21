//! A `ZoteroClient` talks to either the local Zotero desktop app (the
//! "local API" it exposes on `127.0.0.1` while running) or the hosted
//! web API at `api.zotero.org`. Both implementations share the same
//! trait so the rest of the code (import, tools, API routes) never has
//! to know which one is configured.

use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};

use super::types::{ZoteroCreator, ZoteroItem, ZoteroStatus};

pub const DEFAULT_LOCAL_BASE: &str = "http://127.0.0.1:23119";
pub const DEFAULT_WEB_BASE: &str = "https://api.zotero.org";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const PDF_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_JSON_BYTES: usize = 10 * 1024 * 1024;
const MAX_PDF_BYTES: usize = 100 * 1024 * 1024;

const LOCAL_NOT_RUNNING_HINT: &str = "Zotero ist nicht erreichbar. Bitte Zotero starten und unter Einstellungen → Erweitert → Allgemein die Option „Anderen Anwendungen auf diesem Computer erlauben, mit Zotero zu kommunizieren“ aktivieren.";

#[derive(Debug, Clone, thiserror::Error)]
pub enum ZoteroError {
    #[error("{0}")]
    NotRunning(String),
    #[error("Zotero hat die Anmeldung abgelehnt (API-Key prüfen).")]
    Unauthorized,
    #[error("Eintrag wurde in Zotero nicht gefunden.")]
    NotFound,
    #[error("Netzwerkfehler: {0}")]
    Network(String),
    #[error("Antwort war zu groß.")]
    TooLarge,
    #[error("Antwort konnte nicht gelesen werden: {0}")]
    Parse(String),
    #[error("die heruntergeladene Datei war kein gültiges PDF")]
    NotPdf,
    #[error("{0}")]
    Other(String),
}

/// Talks to a Zotero library: searching items, fetching one item's full
/// metadata, and downloading a PDF attachment's bytes.
#[async_trait]
pub trait ZoteroClient: Send + Sync {
    async fn status(&self) -> Result<ZoteroStatus, ZoteroError>;
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<ZoteroItem>, ZoteroError>;
    async fn get_item(&self, key: &str) -> Result<ZoteroItem, ZoteroError>;
    async fn get_pdf(&self, attachment_key: &str) -> Result<Vec<u8>, ZoteroError>;
}

// --- Shared Zotero API JSON shape -----------------------------------

#[derive(Debug, Deserialize)]
struct RawItemEnvelope {
    key: String,
    data: RawItemData,
}

#[derive(Debug, Deserialize, Default)]
struct RawItemData {
    #[serde(rename = "itemType", default)]
    item_type: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    creators: Vec<RawCreator>,
    #[serde(default)]
    date: Option<String>,
    #[serde(rename = "DOI", default)]
    doi: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(rename = "publicationTitle", default)]
    publication_title: Option<String>,
    #[serde(default)]
    volume: Option<String>,
    #[serde(default)]
    issue: Option<String>,
    #[serde(default)]
    pages: Option<String>,
    #[serde(default)]
    publisher: Option<String>,
    #[serde(default)]
    place: Option<String>,
    #[serde(rename = "abstractNote", default)]
    abstract_note: Option<String>,
    #[serde(default)]
    tags: Vec<RawTag>,
    #[serde(rename = "contentType", default)]
    content_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawCreator {
    #[serde(rename = "firstName", default)]
    first_name: Option<String>,
    #[serde(rename = "lastName", default)]
    last_name: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(rename = "creatorType", default)]
    creator_type: String,
}

#[derive(Debug, Deserialize)]
struct RawTag {
    tag: String,
}

fn item_from_raw(env: RawItemEnvelope) -> ZoteroItem {
    let creators = env
        .data
        .creators
        .into_iter()
        .map(|c| ZoteroCreator {
            family: c.last_name.or_else(|| c.name.clone()),
            given: c.first_name,
            creator_type: c.creator_type,
        })
        .collect();
    ZoteroItem {
        key: env.key,
        item_type: env.data.item_type,
        title: env.data.title.unwrap_or_default(),
        creators,
        year: None,
        date: env.data.date,
        doi: env.data.doi,
        url: env.data.url,
        publication_title: env.data.publication_title,
        volume: env.data.volume,
        issue: env.data.issue,
        pages: env.data.pages,
        publisher: env.data.publisher,
        place: env.data.place,
        abstract_note: env.data.abstract_note,
        citekey: None,
        pdf_attachment_key: None,
        tags: env.data.tags.into_iter().map(|t| t.tag).collect(),
    }
}

async fn read_capped(resp: reqwest::Response, cap: usize) -> Result<Vec<u8>, ZoteroError> {
    if let Some(len) = resp.content_length() {
        if len as usize > cap {
            return Err(ZoteroError::TooLarge);
        }
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| ZoteroError::Network(e.to_string()))?;
    if bytes.len() > cap {
        return Err(ZoteroError::TooLarge);
    }
    Ok(bytes.to_vec())
}

fn parse_items(bytes: &[u8]) -> Result<Vec<ZoteroItem>, ZoteroError> {
    let raw: Vec<RawItemEnvelope> =
        serde_json::from_slice(bytes).map_err(|e| ZoteroError::Parse(e.to_string()))?;
    Ok(raw.into_iter().map(item_from_raw).collect())
}

/// Scans an item's children for the first PDF attachment, returning its
/// key if one is found.
fn first_pdf_attachment(bytes: &[u8]) -> Result<Option<String>, ZoteroError> {
    let raw: Vec<RawItemEnvelope> =
        serde_json::from_slice(bytes).map_err(|e| ZoteroError::Parse(e.to_string()))?;
    Ok(raw
        .into_iter()
        .find(|e| {
            e.data.item_type == "attachment"
                && e.data.content_type.as_deref() == Some("application/pdf")
        })
        .map(|e| e.key))
}

fn build_http_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .user_agent(crate::llm::http_client::user_agent())
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("static client config is always valid")
}

// --- Local Zotero (desktop app) --------------------------------------

/// Talks to the Zotero desktop app's local HTTP API. Only ever reachable
/// from the backend process itself; no route proxies arbitrary paths to
/// it.
pub struct LocalZotero {
    http: reqwest::Client,
    base_url: String,
}

impl fmt::Debug for LocalZotero {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalZotero")
            .field("base_url", &self.base_url)
            .finish()
    }
}

impl LocalZotero {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            http: build_http_client(REQUEST_TIMEOUT),
            base_url: base_url.into(),
        }
    }

    fn map_connection_error(err: reqwest::Error) -> ZoteroError {
        if err.is_connect() || err.is_timeout() {
            ZoteroError::NotRunning(LOCAL_NOT_RUNNING_HINT.to_string())
        } else {
            ZoteroError::Network(err.to_string())
        }
    }

    async fn fetch_children(&self, key: &str) -> Result<Vec<u8>, ZoteroError> {
        let url = format!("{}/api/users/0/items/{key}/children", self.base_url);
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(Self::map_connection_error)?;
        if !resp.status().is_success() {
            return Ok(b"[]".to_vec());
        }
        read_capped(resp, MAX_JSON_BYTES).await
    }

    async fn resolve_citekeys(&self, keys: &[String]) -> std::collections::HashMap<String, String> {
        let mut out = std::collections::HashMap::new();
        if keys.is_empty() {
            return out;
        }
        let item_keys: Vec<String> = keys.iter().map(|k| format!("0_{k}")).collect();
        let body = json!({
            "jsonrpc": "2.0",
            "method": "item.citationkey",
            "params": [item_keys],
        });
        let url = format!("{}/better-bibtex/json-rpc", self.base_url);
        let Ok(resp) = self.http.post(&url).json(&body).send().await else {
            return out;
        };
        if !resp.status().is_success() {
            return out;
        }
        let Ok(bytes) = read_capped(resp, MAX_JSON_BYTES).await else {
            return out;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            return out;
        };
        if let Some(result) = value.get("result").and_then(|r| r.as_object()) {
            for (item_key, citekey) in result {
                if let Some(original_key) = item_key.split('_').nth(1) {
                    if let Some(citekey) = citekey.as_str() {
                        out.insert(original_key.to_string(), citekey.to_string());
                    }
                }
            }
        }
        out
    }

    async fn check_better_bibtex(&self) -> bool {
        let body = json!({ "jsonrpc": "2.0", "method": "item.citationkey", "params": [[]] });
        let url = format!("{}/better-bibtex/json-rpc", self.base_url);
        matches!(self.http.post(&url).json(&body).send().await, Ok(resp) if resp.status().is_success())
    }
}

#[async_trait]
impl ZoteroClient for LocalZotero {
    async fn status(&self) -> Result<ZoteroStatus, ZoteroError> {
        let url = format!("{}/api/users/0/items?limit=1", self.base_url);
        match self.http.get(&url).send().await {
            Ok(resp) if resp.status().is_success() || resp.status().as_u16() < 500 => {
                let better_bibtex = self.check_better_bibtex().await;
                Ok(ZoteroStatus {
                    reachable: true,
                    better_bibtex,
                    message: None,
                })
            }
            Ok(_) => Ok(ZoteroStatus {
                reachable: false,
                better_bibtex: false,
                message: Some(LOCAL_NOT_RUNNING_HINT.to_string()),
            }),
            Err(err) if err.is_connect() || err.is_timeout() => Ok(ZoteroStatus {
                reachable: false,
                better_bibtex: false,
                message: Some(LOCAL_NOT_RUNNING_HINT.to_string()),
            }),
            Err(err) => Err(ZoteroError::Network(err.to_string())),
        }
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<ZoteroItem>, ZoteroError> {
        let url = format!(
            "{}/api/users/0/items?q={}&qmode=titleCreatorYear&limit={limit}&itemType=-attachment",
            self.base_url,
            urlencoding::encode(query)
        );
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(Self::map_connection_error)?;
        if !resp.status().is_success() {
            return Err(ZoteroError::Other(format!(
                "Zotero antwortete mit Status {}",
                resp.status()
            )));
        }
        let bytes = read_capped(resp, MAX_JSON_BYTES).await?;
        let mut items = parse_items(&bytes)?;

        let keys: Vec<String> = items.iter().map(|i| i.key.clone()).collect();
        let citekeys = self.resolve_citekeys(&keys).await;
        for item in &mut items {
            item.citekey = citekeys.get(&item.key).cloned();
        }
        Ok(items)
    }

    async fn get_item(&self, key: &str) -> Result<ZoteroItem, ZoteroError> {
        let url = format!("{}/api/users/0/items/{key}", self.base_url);
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(Self::map_connection_error)?;
        if resp.status().as_u16() == 404 {
            return Err(ZoteroError::NotFound);
        }
        if !resp.status().is_success() {
            return Err(ZoteroError::Other(format!(
                "Zotero antwortete mit Status {}",
                resp.status()
            )));
        }
        let bytes = read_capped(resp, MAX_JSON_BYTES).await?;
        let raw: RawItemEnvelope =
            serde_json::from_slice(&bytes).map_err(|e| ZoteroError::Parse(e.to_string()))?;
        let mut item = item_from_raw(raw);

        let children_bytes = self.fetch_children(key).await?;
        item.pdf_attachment_key = first_pdf_attachment(&children_bytes)?;

        let citekeys = self.resolve_citekeys(&[key.to_string()]).await;
        item.citekey = citekeys.get(key).cloned();
        Ok(item)
    }

    async fn get_pdf(&self, attachment_key: &str) -> Result<Vec<u8>, ZoteroError> {
        let url = format!("{}/api/users/0/items/{attachment_key}/file", self.base_url);
        let http = build_http_client(PDF_TIMEOUT);
        let resp = http
            .get(&url)
            .send()
            .await
            .map_err(Self::map_connection_error)?;
        let status = resp.status();
        if status.is_redirection() {
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| ZoteroError::Other("Weiterleitung ohne Ziel".to_string()))?
                .to_string();
            // Only a Zotero on this machine may point us at a file on disk.
            if !is_loopback_base(&self.base_url) {
                return Err(ZoteroError::Other(
                    "Dateiverweise werden nur von einem lokalen Zotero angenommen".to_string(),
                ));
            }
            return read_local_file_redirect(&location).await;
        }
        if status.as_u16() == 404 {
            return Err(ZoteroError::NotFound);
        }
        if !status.is_success() {
            return Err(ZoteroError::Other(format!(
                "Zotero antwortete mit Status {status}"
            )));
        }
        read_capped(resp, MAX_PDF_BYTES).await
    }
}

/// Whether `base_url` points at this machine.
fn is_loopback_base(base_url: &str) -> bool {
    let Ok(url) = url::Url::parse(base_url) else {
        return false;
    };
    match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Reads a PDF the local Zotero API redirected to via a `file://` URL,
/// refusing anything that isn't an on-disk, size-capped `.pdf` file.
async fn read_local_file_redirect(location: &str) -> Result<Vec<u8>, ZoteroError> {
    let path = url::Url::parse(location)
        .ok()
        .filter(|u| u.scheme() == "file")
        .and_then(|u| u.to_file_path().ok())
        .ok_or_else(|| ZoteroError::Other("unerwartetes Weiterleitungsziel".to_string()))?;
    let path = path.as_path();
    if path.extension().and_then(|e| e.to_str()) != Some("pdf") {
        return Err(ZoteroError::NotPdf);
    }
    let metadata = tokio::fs::metadata(path)
        .await
        .map_err(|e| ZoteroError::Other(format!("Datei nicht lesbar: {e}")))?;
    if !metadata.is_file() {
        return Err(ZoteroError::Other(
            "Ziel ist keine reguläre Datei".to_string(),
        ));
    }
    if metadata.len() as usize > MAX_PDF_BYTES {
        return Err(ZoteroError::TooLarge);
    }
    tokio::fs::read(path)
        .await
        .map_err(|e| ZoteroError::Other(format!("Datei nicht lesbar: {e}")))
}

// --- Web Zotero (api.zotero.org) --------------------------------------

/// Talks to the hosted Zotero web API.
pub struct WebZotero {
    http: reqwest::Client,
    base_url: String,
    user_id: String,
    api_key: String,
}

impl fmt::Debug for WebZotero {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebZotero")
            .field("base_url", &self.base_url)
            .field("user_id", &self.user_id)
            .field("api_key", &"***")
            .finish()
    }
}

impl WebZotero {
    pub fn new(
        base_url: impl Into<String>,
        user_id: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Self {
        Self {
            http: build_http_client(REQUEST_TIMEOUT),
            base_url: base_url.into(),
            user_id: user_id.into(),
            api_key: api_key.into(),
        }
    }

    fn request(&self, url: &str) -> reqwest::RequestBuilder {
        self.http
            .get(url)
            .header("Zotero-API-Key", &self.api_key)
            .header("Zotero-API-Version", "3")
    }

    fn map_status(status: reqwest::StatusCode) -> ZoteroError {
        match status.as_u16() {
            403 => ZoteroError::Unauthorized,
            404 => ZoteroError::NotFound,
            _ => ZoteroError::Other(format!("Zotero antwortete mit Status {status}")),
        }
    }
}

#[async_trait]
impl ZoteroClient for WebZotero {
    async fn status(&self) -> Result<ZoteroStatus, ZoteroError> {
        let url = format!("{}/users/{}/items?limit=1", self.base_url, self.user_id);
        let resp = self
            .request(&url)
            .send()
            .await
            .map_err(|e| ZoteroError::Network(e.to_string()))?;
        if resp.status().as_u16() == 403 {
            return Ok(ZoteroStatus {
                reachable: false,
                better_bibtex: false,
                message: Some(ZoteroError::Unauthorized.to_string()),
            });
        }
        if !resp.status().is_success() {
            return Ok(ZoteroStatus {
                reachable: false,
                better_bibtex: false,
                message: Some(format!("Zotero antwortete mit Status {}", resp.status())),
            });
        }
        Ok(ZoteroStatus {
            reachable: true,
            better_bibtex: false,
            message: None,
        })
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<ZoteroItem>, ZoteroError> {
        let url = format!(
            "{}/users/{}/items?q={}&limit={limit}&itemType=-attachment",
            self.base_url,
            self.user_id,
            urlencoding::encode(query)
        );
        let resp = self
            .request(&url)
            .send()
            .await
            .map_err(|e| ZoteroError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(Self::map_status(resp.status()));
        }
        let bytes = read_capped(resp, MAX_JSON_BYTES).await?;
        parse_items(&bytes)
    }

    async fn get_item(&self, key: &str) -> Result<ZoteroItem, ZoteroError> {
        let url = format!("{}/users/{}/items/{key}", self.base_url, self.user_id);
        let resp = self
            .request(&url)
            .send()
            .await
            .map_err(|e| ZoteroError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(Self::map_status(resp.status()));
        }
        let bytes = read_capped(resp, MAX_JSON_BYTES).await?;
        let raw: RawItemEnvelope =
            serde_json::from_slice(&bytes).map_err(|e| ZoteroError::Parse(e.to_string()))?;
        let mut item = item_from_raw(raw);

        let children_url = format!(
            "{}/users/{}/items/{key}/children",
            self.base_url, self.user_id
        );
        let children_resp = self
            .request(&children_url)
            .send()
            .await
            .map_err(|e| ZoteroError::Network(e.to_string()))?;
        if children_resp.status().is_success() {
            let children_bytes = read_capped(children_resp, MAX_JSON_BYTES).await?;
            item.pdf_attachment_key = first_pdf_attachment(&children_bytes)?;
        }
        Ok(item)
    }

    async fn get_pdf(&self, attachment_key: &str) -> Result<Vec<u8>, ZoteroError> {
        let url = format!(
            "{}/users/{}/items/{attachment_key}/file",
            self.base_url, self.user_id
        );
        let http = reqwest::Client::builder()
            .timeout(PDF_TIMEOUT)
            .user_agent(crate::llm::http_client::user_agent())
            .build()
            .expect("static client config is always valid");
        let resp = http
            .get(&url)
            .header("Zotero-API-Key", &self.api_key)
            .header("Zotero-API-Version", "3")
            .send()
            .await
            .map_err(|e| ZoteroError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(Self::map_status(resp.status()));
        }
        read_capped(resp, MAX_PDF_BYTES).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_zotero_debug_redacts_the_api_key() {
        let client = WebZotero::new(DEFAULT_WEB_BASE, "123", "super-secret-key");
        let debug = format!("{client:?}");
        assert!(!debug.contains("super-secret-key"));
        assert!(debug.contains("***"));
    }

    #[test]
    fn parse_items_reads_a_minimal_zotero_response() {
        let json = r#"[{"key":"ABCD1234","data":{"itemType":"journalArticle","title":"Ein Titel","creators":[{"firstName":"Anna","lastName":"Müller","creatorType":"author"}],"date":"2019-03-05","DOI":"10.1/x"}}]"#;
        let items = parse_items(json.as_bytes()).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, "ABCD1234");
        assert_eq!(items[0].title, "Ein Titel");
        assert_eq!(items[0].creators[0].family.as_deref(), Some("Müller"));
        assert_eq!(items[0].doi.as_deref(), Some("10.1/x"));
    }

    #[test]
    fn first_pdf_attachment_finds_the_pdf_child() {
        let json = r#"[
            {"key":"NOTE1","data":{"itemType":"note"}},
            {"key":"ATT1","data":{"itemType":"attachment","contentType":"application/pdf"}}
        ]"#;
        let key = first_pdf_attachment(json.as_bytes()).unwrap();
        assert_eq!(key.as_deref(), Some("ATT1"));
    }

    #[test]
    fn first_pdf_attachment_returns_none_without_a_pdf_child() {
        let json = r#"[{"key":"NOTE1","data":{"itemType":"note"}}]"#;
        let key = first_pdf_attachment(json.as_bytes()).unwrap();
        assert_eq!(key, None);
    }
    #[test]
    fn only_loopback_base_urls_count_as_local() {
        assert!(is_loopback_base("http://127.0.0.1:23119"));
        assert!(is_loopback_base("http://localhost:23119"));
        assert!(is_loopback_base("http://[::1]:23119"));
        assert!(!is_loopback_base("http://192.168.1.20:23119"));
        assert!(!is_loopback_base("https://zotero.example.org"));
        assert!(!is_loopback_base("kein url"));
    }

    #[tokio::test]
    async fn file_redirect_reads_a_pdf_and_refuses_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("Aufsatz mit Leerzeichen.pdf");
        std::fs::write(&pdf, b"%PDF-1.4 test").unwrap();
        let location = url::Url::from_file_path(&pdf).unwrap().to_string();
        let bytes = read_local_file_redirect(&location).await.unwrap();
        assert_eq!(bytes, b"%PDF-1.4 test");

        let txt = dir.path().join("notiz.txt");
        std::fs::write(&txt, b"geheim").unwrap();
        let location = url::Url::from_file_path(&txt).unwrap().to_string();
        assert!(read_local_file_redirect(&location).await.is_err());
        assert!(read_local_file_redirect("http://example.org/a.pdf")
            .await
            .is_err());
    }
}
