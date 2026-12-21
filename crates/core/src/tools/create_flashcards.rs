use async_trait::async_trait;
use serde_json::json;

use crate::db::projects;
use crate::db::sources as db_sources;
use crate::learning::generate;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

/// Generates flashcards from a source's chunks via the project's
/// configured model, grounded exactly like the `/learn/flashcards` API
/// route.
pub struct CreateFlashcardsTool;

#[async_trait]
impl Tool for CreateFlashcardsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "create_flashcards",
            description: "Erstellt Lernkarten aus einer Quelle dieses Projekts.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "source_id": { "type": "string" },
                    "count": { "type": "integer", "minimum": 1, "maximum": 30 }
                },
                "required": ["source_id"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(
        &self,
        ctx: &ToolContext<'_>,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let source_id = args
            .get("source_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArguments("source_id fehlt".into()))?;
        let count = args
            .get("count")
            .and_then(|v| v.as_u64())
            .unwrap_or(10)
            .clamp(1, 30) as usize;

        let project = projects::get(&ctx.state.pool, ctx.project_id)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let source = db_sources::get(&ctx.state.pool, source_id)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        if source.project_id != ctx.project_id {
            return Err(ToolError::Failed(
                "Quelle gehört nicht zu diesem Projekt".into(),
            ));
        }
        if source.status != "ready" {
            return Err(ToolError::Failed(
                "Die Quelle ist noch nicht aufbereitet.".into(),
            ));
        }

        let outcome =
            generate::generate_flashcards(ctx.state, &project, &source, count, None, None, None)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?;

        Ok(ToolOutput {
            content: format!(
                "{} von {} Lernkarten aus „{}“ erstellt ({} verworfen).",
                outcome.created, outcome.requested, source.title, outcome.dropped
            ),
            summary: format!("{} Lernkarten erstellt", outcome.created),
            citations: Vec::new(),
            data: json!({
                "created": outcome.created,
                "requested": outcome.requested,
                "dropped": outcome.dropped,
                "truncated": outcome.truncated,
            }),
        })
    }
}
