use async_trait::async_trait;
use serde_json::json;

use crate::db::sources::{self, SourceRecord};
use crate::harness::citations::{format_excerpts, CitationEntry};
use crate::retrieval::search::{hybrid_search, SearchParams};
use crate::web::service::save_web_source;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

pub struct WebFetchTool;

/// One chunk's citable metadata, independent of whether it came from a
/// search hit or straight out of the chunk table.
struct FetchedChunk {
    id: String,
    text: String,
    page_from: Option<i64>,
    page_to: Option<i64>,
    section: Option<String>,
}

#[async_trait]
impl Tool for WebFetchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "web_fetch",
            description:
                "Ruft eine Webseite ab, speichert sie als Quelle dieses Projekts und liefert zitierfähige Ausschnitte."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "format": "uri" },
                    "query": {
                        "type": "string",
                        "description": "Wonach auf der Seite gesucht werden soll, statt die ersten Abschnitte zu nehmen."
                    }
                },
                "required": ["url"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(
        &self,
        ctx: &ToolContext<'_>,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let url = args
            .get("url")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArguments("url fehlt".to_string()))?;
        let query = args
            .get("query")
            .and_then(|v| v.as_str())
            .filter(|q| !q.trim().is_empty());

        let source = save_web_source(ctx.state, ctx.project_id, url)
            .await
            .map_err(|e| ToolError::Failed(format!("Seite konnte nicht abgerufen werden: {e}")))?;

        let chunks = match query {
            Some(query) => {
                let mut params = SearchParams::new(ctx.project_id, query);
                params.limit = 5;
                params.source_ids = Some(vec![source.id.clone()]);
                let hits = hybrid_search(
                    &ctx.state.pool,
                    ctx.state.embedder.as_deref(),
                    ctx.state.reranker.as_deref(),
                    params,
                )
                .await
                .map_err(|e| {
                    ToolError::Failed(format!("Suche auf der Seite fehlgeschlagen: {e}"))
                })?;
                hits.into_iter()
                    .map(|hit| FetchedChunk {
                        id: hit.chunk.id,
                        text: hit.chunk.text,
                        page_from: hit.chunk.page_from,
                        page_to: hit.chunk.page_to,
                        section: hit.chunk.section,
                    })
                    .collect::<Vec<_>>()
            }
            None => sources::list_chunks(&ctx.state.pool, &source.id, 0, 4)
                .await
                .map_err(|e| ToolError::Failed(format!("Seite konnte nicht gelesen werden: {e}")))?
                .into_iter()
                .map(|chunk| FetchedChunk {
                    id: chunk.id,
                    text: chunk.text,
                    page_from: chunk.page_from,
                    page_to: chunk.page_to,
                    section: chunk.section,
                })
                .collect(),
        };

        if chunks.is_empty() {
            return Ok(ToolOutput {
                content: "Die Seite enthielt keinen nutzbaren Text.".to_string(),
                summary: format!("Seite gelesen: {}", source.title),
                citations: Vec::new(),
                data: json!({ "source_id": source.id, "url": source.url }),
            });
        }

        let mut registry = ctx.citations.lock().await;
        let mut entries_with_text = Vec::with_capacity(chunks.len());
        let mut citations = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            let label = registry.label_for(&chunk.id, || citation_entry(&chunk, &source));
            let entry = registry
                .get(&label)
                .cloned()
                .expect("just registered above");
            entries_with_text.push((entry.clone(), chunk.text));
            citations.push(entry);
        }
        drop(registry);

        Ok(ToolOutput {
            content: format_excerpts(&entries_with_text),
            summary: format!("Seite gelesen: {}", source.title),
            citations,
            data: json!({ "source_id": source.id, "url": source.url, "title": source.title }),
        })
    }
}

fn citation_entry(chunk: &FetchedChunk, source: &SourceRecord) -> CitationEntry {
    CitationEntry {
        label: String::new(),
        chunk_id: chunk.id.clone(),
        source_id: source.id.clone(),
        source_title: source.title.clone(),
        source_kind: source.kind.clone(),
        page_from: chunk.page_from,
        page_to: chunk.page_to,
        section: chunk.section.clone(),
        url: source.url.clone(),
    }
}
