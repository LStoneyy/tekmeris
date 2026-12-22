use async_trait::async_trait;
use serde_json::json;

use crate::db::sources::{self, SourceRecord};
use crate::harness::citations::{
    format_excerpts, truncate_excerpt, CitationEntry, DEFAULT_EXCERPT_CHAR_CAP,
};
use crate::legal::store_case_document;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

pub struct LegalGetCaseTool;

#[async_trait]
impl Tool for LegalGetCaseTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "legal_get_case",
            description:
                "Ruft eine Gerichtsentscheidung über Open Legal Data ab (per Id, z. B. aus legal_search_cases), speichert sie als Quelle dieses Projekts und liefert zitierfähige Ausschnitte."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Die Id der Entscheidung, z. B. aus legal_search_cases."
                    }
                },
                "required": ["id"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(
        &self,
        ctx: &ToolContext<'_>,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let id = args
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArguments("id fehlt".to_string()))?;

        let doc = ctx.state.cases.get(id).await.map_err(|e| {
            ToolError::Failed(format!("Entscheidung konnte nicht abgerufen werden: {e}"))
        })?;

        let source = store_case_document(ctx.state, ctx.project_id, &doc)
            .await
            .map_err(|e| {
                ToolError::Failed(format!("Entscheidung konnte nicht gespeichert werden: {e}"))
            })?;

        let header = format!(
            "{}\nAktenzeichen: {}\nURL: {}",
            source.title,
            doc.file_number.as_deref().unwrap_or("unbekannt"),
            doc.url,
        );

        let chunks = sources::list_chunks(&ctx.state.pool, &source.id, 0, 4)
            .await
            .map_err(|e| {
                ToolError::Failed(format!("Entscheidung konnte nicht gelesen werden: {e}"))
            })?;

        if chunks.is_empty() {
            let excerpt = truncate_excerpt(&doc.text, DEFAULT_EXCERPT_CHAR_CAP);
            return Ok(ToolOutput {
                content: format!("{header}\n\n{excerpt}"),
                summary: format!("Entscheidung gelesen: {}", source.title),
                citations: Vec::new(),
                data: json!({
                    "source_id": source.id,
                    "url": doc.url,
                    "file_number": doc.file_number,
                    "ecli": doc.ecli,
                }),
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
            content: format!(
                "{header}\n\n{}\n\nDas ist der Anfang der Entscheidung. Weitere Stellen, etwa die \
                 Entscheidungsgründe, findest du mit search_sources.",
                format_excerpts(&entries_with_text)
            ),
            summary: format!("Entscheidung gelesen: {}", source.title),
            citations,
            data: json!({
                "source_id": source.id,
                "url": doc.url,
                "file_number": doc.file_number,
                "ecli": doc.ecli,
            }),
        })
    }
}

fn citation_entry(chunk: &sources::ChunkRecord, source: &SourceRecord) -> CitationEntry {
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
