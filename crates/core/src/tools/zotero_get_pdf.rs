use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use tokio::time::Instant;

use crate::db::sources;
use crate::harness::citations::{format_excerpts, CitationEntry};
use crate::zotero;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

pub struct ZoteroGetPdfTool;

const INGEST_WAIT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(250);
const NOT_CONFIGURED: &str = "Zotero ist in diesem Projekt nicht konfiguriert. In den Einstellungen kann die lokale Zotero-App oder die Zotero-Web-API hinterlegt werden.";

#[async_trait]
impl Tool for ZoteroGetPdfTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "zotero_get_pdf",
            description:
                "Importiert einen Zotero-Eintrag samt PDF-Anhang (falls vorhanden) als Projektquelle."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string", "minLength": 1 }
                },
                "required": ["key"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(
        &self,
        ctx: &ToolContext<'_>,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let key = args
            .get("key")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArguments("key fehlt".to_string()))?;

        let Some(client) = zotero::client_from_settings(ctx.state).await else {
            return Ok(ToolOutput {
                content: NOT_CONFIGURED.to_string(),
                summary: "Zotero nicht konfiguriert".to_string(),
                citations: Vec::new(),
                data: json!({}),
            });
        };

        let outcomes = zotero::import_items(
            ctx.state,
            client.as_ref(),
            ctx.project_id,
            std::slice::from_ref(&key.to_string()),
            true,
        )
        .await;
        let outcome = outcomes
            .into_iter()
            .next()
            .ok_or_else(|| ToolError::Failed("Import hat kein Ergebnis geliefert".to_string()))?;

        let Some(mut current) = outcome.source else {
            let message = outcome
                .error
                .unwrap_or_else(|| "unbekannter Fehler".to_string());
            return Ok(ToolOutput {
                content: format!("Der Import ist fehlgeschlagen: {message}"),
                summary: "Zotero-Import fehlgeschlagen".to_string(),
                citations: Vec::new(),
                data: json!({ "key": key }),
            });
        };

        let deadline = Instant::now() + INGEST_WAIT;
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

        let note = if current.kind == "pdf" {
            "Zotero-Eintrag samt PDF importiert."
        } else {
            "Zotero-Eintrag ohne PDF-Anhang importiert; nur ein Referenzeintrag wurde angelegt."
        };

        Ok(ToolOutput {
            content: format!("{note}\n\n{}", format_excerpts(&entries_with_text)),
            summary: format!("Importiert: {}", current.title),
            citations,
            data: json!({ "source_id": current.id, "title": current.title }),
        })
    }
}
