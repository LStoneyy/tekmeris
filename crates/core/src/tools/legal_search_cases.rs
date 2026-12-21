use async_trait::async_trait;
use serde_json::json;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

pub struct LegalSearchCasesTool;

const DEFAULT_LIMIT: u64 = 5;

#[async_trait]
impl Tool for LegalSearchCasesTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "legal_search_cases",
            description:
                "Durchsucht die Rechtsprechungsdatenbank Open Legal Data nach Gerichtsentscheidungen."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 1 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 10, "default": 5 }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(
        &self,
        ctx: &ToolContext<'_>,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let query = args
            .get("query")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArguments("query fehlt".to_string()))?;
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .unwrap_or(DEFAULT_LIMIT) as usize;

        let hits = ctx
            .state
            .cases
            .search(query, limit)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        if hits.is_empty() {
            return Ok(ToolOutput {
                content: "Die Rechtsprechungssuche hat keine Treffer geliefert.".to_string(),
                summary: "Rechtsprechungssuche ohne Treffer".to_string(),
                citations: Vec::new(),
                data: json!({ "hits": [] }),
            });
        }

        let lines: Vec<String> = hits
            .iter()
            .map(|hit| {
                let snippet = hit.snippets.first().cloned().unwrap_or_default();
                format!(
                    "{} ({}, {}) – {} – {}",
                    hit.id,
                    hit.court,
                    hit.date.as_deref().unwrap_or("Datum unbekannt"),
                    hit.url,
                    snippet
                )
            })
            .collect();
        let hit_data: Vec<serde_json::Value> = hits
            .iter()
            .map(|hit| {
                json!({
                    "id": hit.id,
                    "court": hit.court,
                    "date": hit.date,
                    "type": hit.decision_type,
                    "snippets": hit.snippets,
                    "url": hit.url,
                })
            })
            .collect();

        Ok(ToolOutput {
            content: lines.join("\n"),
            summary: format!("{} Entscheidung(en) gefunden", hits.len()),
            citations: Vec::new(),
            data: json!({ "hits": hit_data }),
        })
    }
}
