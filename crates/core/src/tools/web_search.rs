use async_trait::async_trait;
use serde_json::json;

use crate::web::search::resolve_search_provider;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

pub struct WebSearchTool;

#[async_trait]
impl Tool for WebSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "web_search",
            description: "Sucht im Web nach aktuellen Informationen außerhalb der Projektquellen."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 1 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 10, "default": 6 }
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
        let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(6) as usize;

        let provider = match &ctx.state.search_override {
            Some(provider) => provider.clone(),
            None => resolve_search_provider(&ctx.state.pool, ctx.state.http_client.clone())
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?,
        };

        let results = provider
            .search(query, limit)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        if results.is_empty() {
            return Ok(ToolOutput {
                content: "Die Websuche hat keine Ergebnisse geliefert.".to_string(),
                summary: "Websuche ohne Treffer".to_string(),
                citations: Vec::new(),
                data: json!({ "results": [] }),
            });
        }

        let mut content = String::new();
        for (i, result) in results.iter().enumerate() {
            content.push_str(&format!(
                "{}. {} — {}\n   {}\n",
                i + 1,
                result.title,
                result.url,
                result.snippet
            ));
        }
        content.push_str(
            "\nDiese Treffer sind nur Suchausschnitte und nicht zitierfähig. Rufe web_fetch mit der passenden URL auf, um eine Seite zu lesen und zu zitieren.",
        );

        Ok(ToolOutput {
            content,
            summary: format!("{} Websuch-Treffer für „{query}“", results.len()),
            citations: Vec::new(),
            data: json!({ "results": results }),
        })
    }
}
