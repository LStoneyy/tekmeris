use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use tokio::time::Instant;

use crate::db::sources;
use crate::harness::citations::{format_excerpts, CitationEntry};
use crate::literature::providers::crossref_lookup_doi;
use crate::literature::{self, types::normalize_doi, LitRecord};

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

pub struct FetchOpenAccessPdfTool;

const INGEST_WAIT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(250);

#[async_trait]
impl Tool for FetchOpenAccessPdfTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "fetch_open_access_pdf",
            description:
                "Importiert eine Publikation anhand ihres DOI als Projektquelle, inklusive Open-Access-PDF, falls eines verfügbar ist."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "doi": { "type": "string", "minLength": 1 }
                },
                "required": ["doi"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(
        &self,
        ctx: &ToolContext<'_>,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let doi_raw = args
            .get("doi")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArguments("doi fehlt".to_string()))?;
        let doi = normalize_doi(doi_raw);
        if doi.is_empty() {
            return Err(ToolError::InvalidArguments("doi ist leer".to_string()));
        }

        let base_urls = literature::base_urls_for(ctx.state);
        let http = literature::build_http_client();
        let mut record = crossref_lookup_doi(&http, &base_urls.crossref, &doi)
            .await
            .map_err(|e| ToolError::Failed(format!("Metadaten konnten nicht geladen werden: {e}")))?
            .unwrap_or_else(|| LitRecord {
                title: doi.clone(),
                doi: Some(doi.clone()),
                ..Default::default()
            });
        record.doi = Some(doi.clone());
        let had_oa_pdf = record.oa_pdf_url.is_some();

        let source = literature::import_record(ctx.state, ctx.project_id, &record, true)
            .await
            .map_err(|e| ToolError::Failed(format!("Import fehlgeschlagen: {e}")))?;

        let deadline = Instant::now() + INGEST_WAIT;
        let mut current = source;
        while current.status == "pending" || current.status == "processing" {
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
            current = sources::get(&ctx.state.pool, &current.id)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?;
        }

        if current.status == "failed" {
            return Ok(ToolOutput {
                content: format!(
                    "Der Import ist fehlgeschlagen: {}",
                    current.error.clone().unwrap_or_default()
                ),
                summary: format!("Import fehlgeschlagen: {}", current.title),
                citations: Vec::new(),
                data: json!({ "source_id": current.id }),
            });
        }

        let chunks = sources::list_chunks(&ctx.state.pool, &current.id, 0, 4)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        if chunks.is_empty() {
            return Ok(ToolOutput {
                content: "Die Quelle wurde importiert, enthält aber noch keinen nutzbaren Text."
                    .to_string(),
                summary: format!("Importiert: {}", current.title),
                citations: Vec::new(),
                data: json!({ "source_id": current.id }),
            });
        }

        let mut registry = ctx.citations.lock().await;
        let mut entries_with_text = Vec::with_capacity(chunks.len());
        let mut citations = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            let label = registry.label_for(&chunk.id, || CitationEntry {
                label: String::new(),
                chunk_id: chunk.id.clone(),
                source_id: current.id.clone(),
                source_title: current.title.clone(),
                source_kind: current.kind.clone(),
                page_from: chunk.page_from,
                page_to: chunk.page_to,
                section: chunk.section.clone(),
                url: current.url.clone(),
            });
            let entry = registry
                .get(&label)
                .cloned()
                .expect("just registered above");
            entries_with_text.push((entry.clone(), chunk.text));
            citations.push(entry);
        }
        drop(registry);

        let note = if had_oa_pdf || current.kind == "pdf" {
            "Open-Access-PDF importiert."
        } else {
            "Kein Open-Access-PDF gefunden; nur ein Referenzeintrag mit Abstract wurde importiert."
        };

        Ok(ToolOutput {
            content: format!("{note}\n\n{}", format_excerpts(&entries_with_text)),
            summary: format!("Importiert: {}", current.title),
            citations,
            data: json!({ "source_id": current.id, "title": current.title }),
        })
    }
}
