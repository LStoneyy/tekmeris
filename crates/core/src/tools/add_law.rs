use async_trait::async_trait;
use serde_json::json;

use crate::legal::import_law;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

pub struct AddLawTool;

#[async_trait]
impl Tool for AddLawTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "add_law",
            description:
                "Importiert ein Gesetz von gesetze-im-internet.de (per Slug, z. B. aus search_laws) als Quelle dieses Projekts."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "slug": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Der Slug des Gesetzes, z. B. \"ustg_1980\"."
                    }
                },
                "required": ["slug"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(
        &self,
        ctx: &ToolContext<'_>,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let slug = args
            .get("slug")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArguments("slug fehlt".to_string()))?;

        let doc =
            ctx.state.laws.fetch(slug).await.map_err(|e| {
                ToolError::Failed(format!("Gesetz konnte nicht abgerufen werden: {e}"))
            })?;

        let (source, norm_count, absatz_count) = import_law(ctx.state, ctx.project_id, &doc)
            .await
            .map_err(|e| {
                ToolError::Failed(format!("Gesetz konnte nicht gespeichert werden: {e}"))
            })?;

        Ok(ToolOutput {
            content: format!(
                "{} importiert: {} Paragraphen, {} Absätze.",
                source.title, norm_count, absatz_count
            ),
            summary: format!("{} importiert", source.title),
            citations: Vec::new(),
            data: json!({ "source_id": source.id, "title": source.title }),
        })
    }
}
