use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::Deserialize;

use super::ingest::{
    Block, DocumentIngestor, ExtractedDocument, ExtractedPage, IngestError, SourceKind,
};

/// Hard ceiling on how long a Docling conversion request may run. OCR of a
/// large scanned document can be genuinely slow.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Hard ceiling on the response body size, to avoid buffering an
/// unbounded amount of memory for a misbehaving or malicious service.
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// Ingestor backed by a Docling HTTP service (`POST {base_url}/v1/convert/file`).
#[derive(Debug, Clone)]
pub struct DoclingIngestor {
    pub base_url: String,
    pub client: reqwest::Client,
}

impl DoclingIngestor {
    pub fn new(base_url: String, client: reqwest::Client) -> Self {
        Self { base_url, client }
    }
}

#[derive(Debug, Deserialize)]
struct DoclingResponse {
    document: Option<DoclingDocumentWrapper>,
    status: String,
}

#[derive(Debug, Deserialize)]
struct DoclingDocumentWrapper {
    json_content: Option<DoclingDocumentJson>,
}

#[derive(Debug, Deserialize, Default)]
struct DoclingDocumentJson {
    #[serde(default)]
    texts: Vec<DoclingText>,
}

#[derive(Debug, Deserialize)]
struct DoclingText {
    label: String,
    text: String,
    #[serde(default)]
    #[allow(dead_code)]
    level: Option<u8>,
    #[serde(default)]
    prov: Vec<DoclingProv>,
}

#[derive(Debug, Deserialize)]
struct DoclingProv {
    #[serde(default)]
    page_no: Option<u32>,
}

#[async_trait]
impl DocumentIngestor for DoclingIngestor {
    async fn extract(
        &self,
        file: &Path,
        _kind: SourceKind,
    ) -> Result<ExtractedDocument, IngestError> {
        let bytes = tokio::fs::read(file).await?;
        let filename = file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "document".to_string());

        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name(filename)
            .mime_str("application/octet-stream")
            .map_err(|e| IngestError::Parse(format!("building upload part: {e}")))?;
        let form = reqwest::multipart::Form::new()
            .text("to_formats", "json")
            .text("do_ocr", "true")
            .part("files", part);

        let url = format!("{}/v1/convert/file", self.base_url.trim_end_matches('/'));
        let response = self
            .client
            .post(url)
            .timeout(REQUEST_TIMEOUT)
            .multipart(form)
            .send()
            .await
            .map_err(|e| IngestError::Network(e.to_string()))?;

        if !response.status().is_success() {
            let status = response.status();
            return Err(IngestError::Remote(format!(
                "docling returned status {status}"
            )));
        }

        let body = read_capped(response).await?;

        let parsed: DoclingResponse = serde_json::from_slice(&body)
            .map_err(|e| IngestError::Parse(format!("docling response: {e}")))?;

        if parsed.status != "success" {
            return Err(IngestError::Remote(format!(
                "docling conversion status: {}",
                parsed.status
            )));
        }

        let json_content = parsed
            .document
            .and_then(|d| d.json_content)
            .ok_or_else(|| IngestError::Parse("docling response missing json_content".into()))?;

        let doc = document_from_texts(json_content.texts);
        if doc.pages.iter().all(|p| p.blocks.is_empty()) {
            return Err(IngestError::NoText);
        }
        Ok(doc)
    }
}

async fn read_capped(response: reqwest::Response) -> Result<Vec<u8>, IngestError> {
    let mut stream = response.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| IngestError::Network(e.to_string()))?;
        buf.extend_from_slice(&chunk);
        if buf.len() > MAX_RESPONSE_BYTES {
            return Err(IngestError::Remote(
                "docling response exceeded the size limit".into(),
            ));
        }
    }
    Ok(buf)
}

/// Groups a flat, ordered list of Docling text items by page, mapping
/// `title`/`section_header` to headings, skipping running headers and
/// footers, and treating everything else as a paragraph.
fn document_from_texts(texts: Vec<DoclingText>) -> ExtractedDocument {
    use std::collections::BTreeMap;

    let mut by_page: BTreeMap<Option<u32>, Vec<Block>> = BTreeMap::new();
    let mut page_order: Vec<Option<u32>> = Vec::new();

    for item in texts {
        if matches!(item.label.as_str(), "page_header" | "page_footer") {
            continue;
        }
        let text = item.text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        let page_no = item.prov.first().and_then(|p| p.page_no);
        let block = match item.label.as_str() {
            "title" => Block::Heading { level: 1, text },
            "section_header" => Block::Heading {
                level: item.level.unwrap_or(2),
                text,
            },
            _ => Block::Paragraph(text),
        };
        if !by_page.contains_key(&page_no) {
            page_order.push(page_no);
        }
        by_page.entry(page_no).or_default().push(block);
    }

    let pages = page_order
        .into_iter()
        .map(|page_no| ExtractedPage {
            page_no,
            blocks: by_page.remove(&page_no).unwrap_or_default(),
        })
        .collect();

    ExtractedDocument {
        title: None,
        pages,
        ingestor_used: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn write_temp_file() -> tempfile::NamedTempFile {
        use std::io::Write;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(b"%PDF-1.4 fake").unwrap();
        f
    }

    #[tokio::test]
    async fn parses_a_successful_docling_response_into_pages() {
        let server = MockServer::start().await;
        let body = json!({
            "status": "success",
            "document": {
                "json_content": {
                    "texts": [
                        {"label": "title", "text": "Titel", "prov": [{"page_no": 1}]},
                        {"label": "text", "text": "Erster Absatz.", "prov": [{"page_no": 1}]},
                        {"label": "page_header", "text": "Running Header", "prov": [{"page_no": 1}]},
                        {"label": "section_header", "text": "Kapitel", "level": 2, "prov": [{"page_no": 2}]},
                        {"label": "paragraph", "text": "Zweiter Absatz.", "prov": [{"page_no": 2}]}
                    ]
                }
            }
        });
        Mock::given(method("POST"))
            .and(path("/v1/convert/file"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;

        let ingestor = DoclingIngestor::new(server.uri(), reqwest::Client::new());
        let f = write_temp_file().await;
        let doc = ingestor.extract(f.path(), SourceKind::Pdf).await.unwrap();

        assert_eq!(doc.pages.len(), 2);
        assert_eq!(doc.pages[0].page_no, Some(1));
        assert_eq!(
            doc.pages[0].blocks[0],
            Block::Heading {
                level: 1,
                text: "Titel".into()
            }
        );
        assert_eq!(
            doc.pages[0].blocks[1],
            Block::Paragraph("Erster Absatz.".into())
        );
        assert_eq!(doc.pages[0].blocks.len(), 2, "page_header must be skipped");
        assert_eq!(
            doc.pages[1].blocks[0],
            Block::Heading {
                level: 2,
                text: "Kapitel".into()
            }
        );
    }

    #[tokio::test]
    async fn non_success_status_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/convert/file"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "failure",
                "document": null
            })))
            .mount(&server)
            .await;

        let ingestor = DoclingIngestor::new(server.uri(), reqwest::Client::new());
        let f = write_temp_file().await;
        let err = ingestor
            .extract(f.path(), SourceKind::Pdf)
            .await
            .unwrap_err();
        assert!(matches!(err, IngestError::Remote(_)));
    }

    #[tokio::test]
    async fn http_error_status_is_mapped_to_remote_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/convert/file"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let ingestor = DoclingIngestor::new(server.uri(), reqwest::Client::new());
        let f = write_temp_file().await;
        let err = ingestor
            .extract(f.path(), SourceKind::Pdf)
            .await
            .unwrap_err();
        assert!(matches!(err, IngestError::Remote(_)));
    }
}
