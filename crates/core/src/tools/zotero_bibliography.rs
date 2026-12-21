use async_trait::async_trait;
use serde_json::json;

use crate::bibliography::{build_bib_sources, format_bibliography};
use crate::db::projects;
use crate::db::sources as db_sources;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

const DEFAULT_STYLE: &str = "apa";
const DEFAULT_LOCALE: &str = "de-DE";

/// Formats the project's own sources as a reference list, in the
/// project's citation style (or an explicitly requested one). Works
/// without Zotero being configured at all: it formats whatever
/// bibliographic data the project's sources already carry.
pub struct ZoteroBibliographyTool;

#[async_trait]
impl Tool for ZoteroBibliographyTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "zotero_bibliography",
            description:
                "Erstellt das Literaturverzeichnis dieses Projekts im hinterlegten Zitationsstil."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "style": {
                        "type": "string",
                        "description": "Zitationsstil, falls abweichend vom Projektstil (z. B. \"apa\", \"ieee\")."
                    }
                },
                "additionalProperties": false
            }),
        }
    }

    async fn call(
        &self,
        ctx: &ToolContext<'_>,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let requested_style = args.get("style").and_then(|v| v.as_str());

        let project = projects::get(&ctx.state.pool, ctx.project_id)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let style = requested_style
            .map(str::to_string)
            .or(project.citation_style)
            .unwrap_or_else(|| DEFAULT_STYLE.to_string());

        let sources = db_sources::list_for_project(&ctx.state.pool, ctx.project_id)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let bib_sources = build_bib_sources(&sources);

        if bib_sources.is_empty() {
            return Ok(ToolOutput {
                content:
                    "Dieses Projekt enthält noch keine Quellen mit ausreichenden Literaturangaben."
                        .to_string(),
                summary: "Literaturverzeichnis ist leer".to_string(),
                citations: Vec::new(),
                data: json!({ "style": style, "entries": [] }),
            });
        }

        let entries = format_bibliography(&bib_sources, &style, DEFAULT_LOCALE)
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        let content = entries
            .iter()
            .map(|e| e.text.clone())
            .collect::<Vec<_>>()
            .join("\n\n");

        Ok(ToolOutput {
            content,
            summary: format!(
                "Literaturverzeichnis ({} Einträge, Stil {style})",
                entries.len()
            ),
            citations: Vec::new(),
            data: json!({ "style": style, "entries": entries }),
        })
    }
}
