use async_trait::async_trait;
use serde_json::json;

use crate::db::notes;
use crate::db::sources as db_sources;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

/// Lets the model write a note (or a short summary) itself, optionally
/// grounding it in specific chunks it has already seen via
/// `search_sources`. Unknown chunk ids, or chunks from another
/// project's source, are silently dropped rather than failing the call.
pub struct CreateNoteTool;

#[async_trait]
impl Tool for CreateNoteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "create_note",
            description:
                "Legt eine Notiz in diesem Projekt an, optional mit Bezug zu bereits gefundenen Textausschnitten."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "body": { "type": "string" },
                    "chunk_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Ids von Textausschnitten (aus search_sources), auf die sich die Notiz stützt."
                    }
                },
                "required": ["title", "body"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(
        &self,
        ctx: &ToolContext<'_>,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let title = args
            .get("title")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArguments("title fehlt".into()))?;
        let body = args
            .get("body")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArguments("body fehlt".into()))?;
        let chunk_ids: Vec<String> = args
            .get("chunk_ids")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        let mut source_refs = Vec::new();
        for chunk_id in &chunk_ids {
            let Ok(chunk) = db_sources::get_chunk(&ctx.state.pool, chunk_id).await else {
                continue;
            };
            let Ok(source) = db_sources::get(&ctx.state.pool, &chunk.source_id).await else {
                continue;
            };
            if source.project_id != ctx.project_id {
                continue;
            }
            source_refs.push(json!({
                "chunk_id": chunk.id,
                "source_id": source.id,
                "source_title": source.title,
                "page_from": chunk.page_from,
                "page_to": chunk.page_to,
                "quote": serde_json::Value::Null,
            }));
        }

        let note = notes::create(
            &ctx.state.pool,
            ctx.project_id,
            "note",
            title,
            body,
            None,
            &json!(source_refs),
        )
        .await
        .map_err(|e| ToolError::Failed(e.to_string()))?;

        Ok(ToolOutput {
            content: format!("Notiz „{}“ angelegt.", note.title),
            summary: format!("Notiz „{}“ angelegt", note.title),
            citations: Vec::new(),
            data: json!({ "note_id": note.id }),
        })
    }
}
