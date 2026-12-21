use async_trait::async_trait;
use serde_json::json;

use crate::db::projects;
use crate::db::sources as db_sources;
use crate::learning::generate;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

/// Generates a quiz from a source's chunks via the project's configured
/// model, grounded exactly like the `/learn/quiz` API route.
pub struct CreateQuizTool;

#[async_trait]
impl Tool for CreateQuizTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "create_quiz",
            description: "Erstellt ein Quiz aus einer Quelle dieses Projekts.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "source_id": { "type": "string" },
                    "count": { "type": "integer", "minimum": 1, "maximum": 20 }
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
            .unwrap_or(5)
            .clamp(1, 20) as usize;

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
            generate::generate_quiz(ctx.state, &project, &source, count, None, None, None)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?;

        Ok(ToolOutput {
            content: format!(
                "Quiz „{}“ mit {} von {} Fragen aus „{}“ erstellt ({} verworfen).",
                outcome.quiz.title,
                outcome.created,
                outcome.requested,
                source.title,
                outcome.dropped
            ),
            summary: format!("Quiz mit {} Fragen erstellt", outcome.created),
            citations: Vec::new(),
            data: json!({
                "quiz_id": outcome.quiz.id,
                "created": outcome.created,
                "requested": outcome.requested,
                "dropped": outcome.dropped,
                "truncated": outcome.truncated,
            }),
        })
    }
}
