use async_trait::async_trait;
use serde_json::json;

use crate::zotero;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

pub struct ZoteroGetItemTool;

const NOT_CONFIGURED: &str = "Zotero ist in diesem Projekt nicht konfiguriert. In den Einstellungen kann die lokale Zotero-App oder die Zotero-Web-API hinterlegt werden.";

#[async_trait]
impl Tool for ZoteroGetItemTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "zotero_get_item",
            description:
                "Lädt die vollständigen Metadaten eines Zotero-Eintrags anhand seines Schlüssels."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string", "minLength": 1 }
                },
                "required": ["key"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(
        &self,
        ctx: &ToolContext<'_>,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let key = args
            .get("key")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArguments("key fehlt".to_string()))?;

        let Some(client) = zotero::client_from_settings(ctx.state).await else {
            return Ok(ToolOutput {
                content: NOT_CONFIGURED.to_string(),
                summary: "Zotero nicht konfiguriert".to_string(),
                citations: Vec::new(),
                data: json!({}),
            });
        };

        let item = match client.get_item(key).await {
            Ok(item) => item,
            Err(err) => {
                return Ok(ToolOutput {
                    content: format!("Der Zotero-Eintrag konnte nicht geladen werden: {err}"),
                    summary: "Zotero-Eintrag nicht geladen".to_string(),
                    citations: Vec::new(),
                    data: json!({}),
                });
            }
        };

        let authors = item
            .creators
            .iter()
            .filter_map(|c| match (&c.given, &c.family) {
                (Some(g), Some(f)) => Some(format!("{g} {f}")),
                (None, Some(f)) => Some(f.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(", ");
        let year = item
            .resolved_year()
            .map(|y| y.to_string())
            .unwrap_or_else(|| "o. J.".to_string());
        let pdf_note = if item.pdf_attachment_key.is_some() {
            "Ein PDF-Anhang ist vorhanden (mit zotero_get_pdf importierbar)."
        } else {
            "Kein PDF-Anhang vorhanden; ein Import legt nur einen Referenzeintrag an."
        };

        let content = format!(
            "{}\n{} ({})\n{}\nDOI: {}\nCitekey: {}\n{}",
            item.title,
            authors,
            year,
            item.publication_title.as_deref().unwrap_or("—"),
            item.doi.as_deref().unwrap_or("kein DOI"),
            item.citekey.as_deref().unwrap_or("unbekannt"),
            pdf_note,
        );

        Ok(ToolOutput {
            content,
            summary: format!("Zotero-Eintrag: {}", item.title),
            citations: Vec::new(),
            data: json!({ "item": item }),
        })
    }
}
