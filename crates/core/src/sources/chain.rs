use std::path::Path;

use async_trait::async_trait;
use sqlx::SqlitePool;

use super::docling::DoclingIngestor;
use super::fallback::FallbackIngestor;
use super::ingest::{DocumentIngestor, ExtractedDocument, IngestError, SourceKind};
use crate::db::settings;

/// Key in the `settings` table holding the Docling base URL, e.g.
/// `"http://127.0.0.1:5001"`. Looked up fresh on every call so changing it
/// in the UI takes effect without a restart.
pub const DOCLING_URL_SETTING_KEY: &str = "docling.url";

/// Ingestor that prefers a configured Docling service and transparently
/// falls back to local extraction (`FallbackIngestor`) whenever Docling
/// is not configured or a call to it fails for any reason.
#[derive(Clone)]
pub struct ChainIngestor {
    pool: SqlitePool,
    http_client: reqwest::Client,
    fallback: FallbackIngestor,
}

impl ChainIngestor {
    pub fn new(pool: SqlitePool, http_client: reqwest::Client) -> Self {
        Self {
            pool,
            http_client,
            fallback: FallbackIngestor,
        }
    }

    async fn docling_url(&self) -> Option<String> {
        let all = settings::get_all(&self.pool).await.ok()?;
        let value = all.get(DOCLING_URL_SETTING_KEY)?;
        let url = value.as_str()?.trim();
        if url.is_empty() {
            None
        } else {
            Some(url.to_string())
        }
    }
}

#[async_trait]
impl DocumentIngestor for ChainIngestor {
    async fn extract(
        &self,
        file: &Path,
        kind: SourceKind,
    ) -> Result<ExtractedDocument, IngestError> {
        if let Some(base_url) = self.docling_url().await {
            let docling = DoclingIngestor::new(base_url, self.http_client.clone());
            match docling.extract(file, kind).await {
                Ok(mut doc) => {
                    doc.ingestor_used = Some("docling");
                    return Ok(doc);
                }
                Err(err) => {
                    tracing::warn!(error = %err, "docling ingestion failed, falling back to local extraction");
                }
            }
        }

        let mut doc = self.fallback.extract(file, kind).await?;
        doc.ingestor_used = Some("fallback");
        Ok(doc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_test_pool;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn falls_back_to_local_extraction_when_docling_is_not_configured() {
        let pool = init_test_pool().await;
        let chain = ChainIngestor::new(pool, reqwest::Client::new());
        let mut f = tempfile::NamedTempFile::new().unwrap();
        std::io::Write::write_all(&mut f, b"Ein Absatz Text.").unwrap();
        let doc = chain.extract(f.path(), SourceKind::Text).await.unwrap();
        assert_eq!(doc.ingestor_used, Some("fallback"));
    }

    #[tokio::test]
    async fn falls_back_when_docling_request_fails() {
        let pool = init_test_pool().await;
        settings::set(&pool, DOCLING_URL_SETTING_KEY, &json!("http://127.0.0.1:1"))
            .await
            .unwrap();
        let chain = ChainIngestor::new(pool, reqwest::Client::new());
        let mut f = tempfile::NamedTempFile::new().unwrap();
        std::io::Write::write_all(&mut f, b"Ein Absatz Text.").unwrap();
        let doc = chain.extract(f.path(), SourceKind::Text).await.unwrap();
        assert_eq!(doc.ingestor_used, Some("fallback"));
    }

    #[tokio::test]
    async fn uses_docling_when_configured_and_successful() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/convert/file"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success",
                "document": {
                    "json_content": {
                        "texts": [
                            {"label": "text", "text": "Docling Text.", "prov": [{"page_no": 1}]}
                        ]
                    }
                }
            })))
            .mount(&server)
            .await;

        let pool = init_test_pool().await;
        settings::set(&pool, DOCLING_URL_SETTING_KEY, &json!(server.uri()))
            .await
            .unwrap();
        let chain = ChainIngestor::new(pool, reqwest::Client::new());
        let mut f = tempfile::NamedTempFile::new().unwrap();
        std::io::Write::write_all(&mut f, b"irrelevant").unwrap();
        let doc = chain.extract(f.path(), SourceKind::Pdf).await.unwrap();
        assert_eq!(doc.ingestor_used, Some("docling"));
    }
}
