use async_trait::async_trait;
use serde_json::json;

use crate::legal::{
    default_index_cache_path, load_or_refresh_index, search_index, DEFAULT_MAX_AGE,
};

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

pub struct SearchLawsTool;

#[async_trait]
impl Tool for SearchLawsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "search_laws",
            description:
                "Durchsucht das Verzeichnis deutscher Bundesgesetze (gesetze-im-internet.de) nach Titel, Slug oder gängiger Abkürzung."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 1 }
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

        let cache_path = default_index_cache_path(&ctx.state.files_dir);
        let entries = load_or_refresh_index(ctx.state.laws.as_ref(), &cache_path, DEFAULT_MAX_AGE)
            .await
            .map_err(|e| {
                ToolError::Failed(format!("Die Gesetzesdatenbank ist nicht erreichbar: {e}"))
            })?;

        let hits = search_index(&entries, query);
        if hits.is_empty() {
            return Ok(ToolOutput {
                content: "Kein passendes Gesetz gefunden.".to_string(),
                summary: "Keine Treffer im Gesetzesverzeichnis".to_string(),
                citations: Vec::new(),
                data: json!({ "hits": [] }),
            });
        }

        let lines: Vec<String> = hits
            .iter()
            .map(|e| format!("{} ({})", e.title, e.slug))
            .collect();
        let hit_data: Vec<serde_json::Value> = hits
            .iter()
            .map(|e| json!({ "slug": e.slug, "title": e.title }))
            .collect();

        Ok(ToolOutput {
            content: lines.join("\n"),
            summary: format!("{} Gesetz(e) gefunden", hits.len()),
            citations: Vec::new(),
            data: json!({ "hits": hit_data }),
        })
    }
}
