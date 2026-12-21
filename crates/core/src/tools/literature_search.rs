use async_trait::async_trait;
use serde_json::json;

use crate::literature;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

pub struct LiteratureSearchTool;

fn abstract_preview(text: &str) -> String {
    let cap = 400;
    if text.chars().count() <= cap {
        text.to_string()
    } else {
        let truncated: String = text.chars().take(cap).collect();
        format!("{truncated}…")
    }
}

#[async_trait]
impl Tool for LiteratureSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "literature_search",
            description:
                "Durchsucht OpenAlex, Crossref und Semantic Scholar nach wissenschaftlicher Literatur."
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

        let result = literature::search(ctx.state, query, limit, None).await;

        if result.records.is_empty() {
            return Ok(ToolOutput {
                content: "Die Literatursuche hat keine Ergebnisse geliefert.".to_string(),
                summary: "Literatursuche ohne Treffer".to_string(),
                citations: Vec::new(),
                data: json!({ "records": [], "provider_errors": result.provider_errors }),
            });
        }

        let mut content = String::new();
        for (i, record) in result.records.iter().enumerate() {
            let authors = record
                .authors
                .iter()
                .filter_map(|a| a.family.clone())
                .collect::<Vec<_>>()
                .join(", ");
            let year = record
                .year
                .map(|y| y.to_string())
                .unwrap_or_else(|| "o. J.".to_string());
            let doi = record.doi.as_deref().unwrap_or("kein DOI");
            let oa = if record.oa_pdf_url.is_some() {
                "ja"
            } else {
                "nein"
            };
            content.push_str(&format!(
                "{}. {} ({}) — {}\n   Zeitschrift/Verlag: {}\n   DOI: {} — Open Access: {}\n",
                i + 1,
                authors,
                year,
                record.title,
                record.venue.as_deref().unwrap_or("unbekannt"),
                doi,
                oa,
            ));
            if let Some(abstract_text) = &record.abstract_text {
                content.push_str(&format!("   {}\n", abstract_preview(abstract_text)));
            }
        }
        content.push_str(
            "\nDiese Treffer sind reine Suchergebnisse und nicht zitierfähig. Importiere einen Treffer (z. B. über fetch_open_access_pdf), bevor du ihn als Beleg verwendest.",
        );

        Ok(ToolOutput {
            content,
            summary: format!("{} Literatur-Treffer für „{query}“", result.records.len()),
            citations: Vec::new(),
            data: json!({ "records": result.records, "provider_errors": result.provider_errors }),
        })
    }
}
