use async_trait::async_trait;
use serde_json::json;

use crate::harness::citations::{truncate_excerpt, DEFAULT_EXCERPT_CHAR_CAP};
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

        let excerpt = truncate_excerpt(&doc.text, DEFAULT_EXCERPT_CHAR_CAP);
        let content = format!(
            "{}\nAktenzeichen: {}\nURL: {}\n\n{}",
            source.title,
            doc.file_number.as_deref().unwrap_or("unbekannt"),
            doc.url,
            excerpt
        );

        Ok(ToolOutput {
            content,
            summary: format!("Entscheidung gelesen: {}", source.title),
            citations: Vec::new(),
            data: json!({
                "source_id": source.id,
                "url": doc.url,
                "file_number": doc.file_number,
                "ecli": doc.ecli,
            }),
        })
    }
}
