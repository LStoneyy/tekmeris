use async_trait::async_trait;
use serde_json::json;

use crate::zotero;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

pub struct ZoteroSearchTool;

const NOT_CONFIGURED: &str = "Zotero ist in diesem Projekt nicht konfiguriert. In den Einstellungen kann die lokale Zotero-App oder die Zotero-Web-API hinterlegt werden.";

#[async_trait]
impl Tool for ZoteroSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "zotero_search",
            description:
                "Durchsucht die konfigurierte Zotero-Bibliothek nach Titel, Autor oder Jahr."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 1 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20, "default": 8 }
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
        let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(8) as usize;

        let Some(client) = zotero::client_from_settings(ctx.state).await else {
            return Ok(ToolOutput {
                content: NOT_CONFIGURED.to_string(),
                summary: "Zotero nicht konfiguriert".to_string(),
                citations: Vec::new(),
                data: json!({ "items": [] }),
            });
        };

        let items = match client.search(query, limit).await {
            Ok(items) => items,
            Err(err) => {
                return Ok(ToolOutput {
                    content: format!("Die Zotero-Suche ist fehlgeschlagen: {err}"),
                    summary: "Zotero-Suche fehlgeschlagen".to_string(),
                    citations: Vec::new(),
                    data: json!({ "items": [] }),
                });
            }
        };

        if items.is_empty() {
            return Ok(ToolOutput {
                content: "Die Zotero-Suche hat keine Treffer geliefert.".to_string(),
                summary: "Zotero-Suche ohne Treffer".to_string(),
                citations: Vec::new(),
                data: json!({ "items": [] }),
            });
        }

        let mut content = String::new();
        for (i, item) in items.iter().enumerate() {
            let authors = item
                .creators
                .iter()
                .filter_map(|c| c.family.clone())
                .collect::<Vec<_>>()
                .join(", ");
            let year = item
                .resolved_year()
                .map(|y| y.to_string())
                .unwrap_or_else(|| "o. J.".to_string());
            content.push_str(&format!(
                "{}. [{}] {} ({}) — {}\n",
                i + 1,
                item.key,
                authors,
                year,
                item.title,
            ));
        }
        content.push_str("\nMit zotero_get_item lassen sich Details ansehen, mit zotero_get_pdf ein Treffer samt PDF importieren.");

        Ok(ToolOutput {
            content,
            summary: format!("{} Zotero-Treffer für „{query}“", items.len()),
            citations: Vec::new(),
            data: json!({ "items": items }),
        })
    }
}
