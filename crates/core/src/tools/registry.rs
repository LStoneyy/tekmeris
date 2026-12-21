use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use crate::harness::modes::ModeSpec;
use crate::llm::ToolDef;

use super::add_law::AddLawTool;
use super::create_flashcards::CreateFlashcardsTool;
use super::create_note::CreateNoteTool;
use super::create_quiz::CreateQuizTool;
use super::documents::{
    AddSlideTool, CreateDocumentTool, EditSlideTool, ListDocumentsTool, ReadDocumentTool,
    RemoveSlideTool, ReplaceInDocumentTool, UpdateDocumentTool,
};
use super::fetch_open_access_pdf::FetchOpenAccessPdfTool;
use super::legal_get_case::LegalGetCaseTool;
use super::legal_search_cases::LegalSearchCasesTool;
use super::literature_search::LiteratureSearchTool;
use super::search_laws::SearchLawsTool;
use super::search_sources::SearchSourcesTool;
use super::web_fetch::WebFetchTool;
use super::web_search::WebSearchTool;
use super::zotero_bibliography::ZoteroBibliographyTool;
use super::zotero_get_item::ZoteroGetItemTool;
use super::zotero_get_pdf::ZoteroGetPdfTool;
use super::zotero_search::ZoteroSearchTool;
use super::{Tool, ToolContext, ToolError, ToolOutput};

/// Name → tool lookup for every tool the server knows about. `for_mode`
/// then narrows that down to what a given mode is allowed to call.
pub struct ToolRegistry {
    tools: HashMap<&'static str, Arc<dyn Tool>>,
}

/// The result of one `execute` call, including timing: useful for the
/// tool-call UI card and for debugging slow tools.
pub struct ToolExecution {
    pub name: String,
    pub arguments: serde_json::Value,
    pub result: Result<ToolOutput, ToolError>,
    pub duration_ms: u64,
}

impl ToolRegistry {
    /// The registry with every built-in tool. Later tasks that add more
    /// tools only need to register them here.
    pub fn builtin() -> Self {
        let mut tools: HashMap<&'static str, Arc<dyn Tool>> = HashMap::new();
        for tool in [
            Arc::new(SearchSourcesTool) as Arc<dyn Tool>,
            Arc::new(WebSearchTool) as Arc<dyn Tool>,
            Arc::new(WebFetchTool) as Arc<dyn Tool>,
            Arc::new(LiteratureSearchTool) as Arc<dyn Tool>,
            Arc::new(FetchOpenAccessPdfTool) as Arc<dyn Tool>,
            Arc::new(ZoteroSearchTool) as Arc<dyn Tool>,
            Arc::new(ZoteroGetItemTool) as Arc<dyn Tool>,
            Arc::new(ZoteroGetPdfTool) as Arc<dyn Tool>,
            Arc::new(ZoteroBibliographyTool) as Arc<dyn Tool>,
            Arc::new(CreateNoteTool) as Arc<dyn Tool>,
            Arc::new(CreateFlashcardsTool) as Arc<dyn Tool>,
            Arc::new(CreateQuizTool) as Arc<dyn Tool>,
            Arc::new(ListDocumentsTool) as Arc<dyn Tool>,
            Arc::new(ReadDocumentTool) as Arc<dyn Tool>,
            Arc::new(CreateDocumentTool) as Arc<dyn Tool>,
            Arc::new(UpdateDocumentTool) as Arc<dyn Tool>,
            Arc::new(ReplaceInDocumentTool) as Arc<dyn Tool>,
            Arc::new(EditSlideTool) as Arc<dyn Tool>,
            Arc::new(AddSlideTool) as Arc<dyn Tool>,
            Arc::new(RemoveSlideTool) as Arc<dyn Tool>,
            Arc::new(SearchLawsTool) as Arc<dyn Tool>,
            Arc::new(AddLawTool) as Arc<dyn Tool>,
            Arc::new(LegalSearchCasesTool) as Arc<dyn Tool>,
            Arc::new(LegalGetCaseTool) as Arc<dyn Tool>,
        ] {
            tools.insert(tool.spec().name, tool);
        }
        Self { tools }
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }

    /// The tools a mode is allowed to use, in the order its spec lists
    /// them. Silently skips a name that isn't registered rather than
    /// panicking, so a typo in a mode spec degrades instead of crashing
    /// the chat.
    pub fn for_mode(&self, spec: &ModeSpec) -> Vec<Arc<dyn Tool>> {
        spec.tools
            .iter()
            .filter_map(|name| self.get(name))
            .collect()
    }

    pub fn to_llm_tools(tools: &[Arc<dyn Tool>]) -> Vec<ToolDef> {
        tools
            .iter()
            .map(|tool| {
                let spec = tool.spec();
                ToolDef {
                    name: spec.name.to_string(),
                    description: spec.description,
                    parameters: spec.parameters,
                }
            })
            .collect()
    }

    /// Runs `name` with `raw_arguments` (the raw string a tool call
    /// carries, JSON or JSON-as-a-string) if it is in `allowed`, parses
    /// and schema-validates the arguments first. Never calls the tool at
    /// all when either check fails.
    pub async fn execute(
        &self,
        allowed: &[&str],
        name: &str,
        raw_arguments: &str,
        ctx: &ToolContext<'_>,
    ) -> ToolExecution {
        let started = Instant::now();
        let fail =
            |result: Result<ToolOutput, ToolError>, arguments: serde_json::Value| ToolExecution {
                name: name.to_string(),
                arguments,
                result,
                duration_ms: started.elapsed().as_millis() as u64,
            };

        if !allowed.contains(&name) {
            return fail(
                Err(ToolError::NotAllowed(name.to_string())),
                serde_json::Value::Null,
            );
        }
        let Some(tool) = self.get(name) else {
            return fail(
                Err(ToolError::NotAllowed(name.to_string())),
                serde_json::Value::Null,
            );
        };

        let arguments = match parse_tool_arguments(raw_arguments) {
            Ok(value) => value,
            Err(message) => {
                return fail(
                    Err(ToolError::InvalidArguments(message)),
                    serde_json::Value::Null,
                );
            }
        };

        let spec = tool.spec();
        if let Err(message) = validate_arguments(&spec.parameters, &arguments) {
            return fail(Err(ToolError::InvalidArguments(message)), arguments);
        }

        let result = tool.call(ctx, arguments.clone()).await;
        fail(result, arguments)
    }
}

/// Parses a tool call's raw argument string as JSON. Tolerates the
/// common case of a provider double-encoding the arguments (a JSON
/// string whose content is itself JSON), but not trailing commas or
/// other invalid JSON.
fn parse_tool_arguments(raw: &str) -> Result<serde_json::Value, String> {
    let trimmed = raw.trim();
    let normalized = if trimmed.is_empty() { "{}" } else { trimmed };
    let value: serde_json::Value = serde_json::from_str(normalized)
        .map_err(|e| format!("Argumente sind kein gültiges JSON: {e}"))?;
    if let serde_json::Value::String(inner) = &value {
        if let Ok(nested) = serde_json::from_str::<serde_json::Value>(inner) {
            return Ok(nested);
        }
    }
    Ok(value)
}

/// Validates `instance` against `schema`, returning a compact,
/// model-readable message (one `<path>: <problem>` entry per violation)
/// instead of the raw validator error type.
fn validate_arguments(
    schema: &serde_json::Value,
    instance: &serde_json::Value,
) -> Result<(), String> {
    let validator = jsonschema::validator_for(schema)
        .map_err(|e| format!("ungültiges Werkzeug-Schema: {e}"))?;
    let messages: Vec<String> = validator
        .iter_errors(instance)
        .map(|err| {
            let path = err.instance_path().to_string();
            let path = if path.is_empty() {
                "<root>".to_string()
            } else {
                path
            };
            format!("{path}: {err}")
        })
        .collect();
    if messages.is_empty() {
        Ok(())
    } else {
        Err(messages.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::modes::{self, Mode};

    #[test]
    fn builtin_registers_search_sources_web_search_and_web_fetch() {
        let registry = ToolRegistry::builtin();
        assert!(registry.get("search_sources").is_some());
        assert!(registry.get("web_search").is_some());
        assert!(registry.get("web_fetch").is_some());
        assert!(registry.get("does_not_exist").is_none());
    }

    #[test]
    fn every_tool_name_in_every_mode_spec_exists_in_the_registry() {
        let registry = ToolRegistry::builtin();
        for mode in [
            Mode::Research,
            Mode::Learn,
            Mode::Write,
            Mode::Invoice,
            Mode::Legal,
            Mode::General,
        ] {
            for name in modes::spec(mode).tools {
                assert!(
                    registry.get(name).is_some(),
                    "tool {name} from {mode:?} spec is missing from the registry"
                );
            }
        }
    }

    #[test]
    fn for_mode_returns_tools_in_spec_order() {
        let registry = ToolRegistry::builtin();
        let spec = modes::spec(Mode::Research);
        let tools = registry.for_mode(&spec);
        let names: Vec<&str> = tools.iter().map(|t| t.spec().name).collect();
        assert_eq!(
            names,
            vec![
                "search_sources",
                "web_search",
                "web_fetch",
                "literature_search",
                "fetch_open_access_pdf",
                "zotero_search",
                "zotero_get_item",
                "zotero_get_pdf",
                "zotero_bibliography",
            ]
        );
    }

    #[test]
    fn to_llm_tools_carries_name_description_and_schema() {
        let registry = ToolRegistry::builtin();
        let tool = registry.get("search_sources").unwrap();
        let defs = ToolRegistry::to_llm_tools(&[tool]);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].name, "search_sources");
        assert!(!defs[0].description.is_empty());
        assert_eq!(defs[0].parameters["type"], "object");
    }

    #[test]
    fn parse_tool_arguments_accepts_plain_json() {
        let value = parse_tool_arguments(r#"{"query": "Miete"}"#).unwrap();
        assert_eq!(value["query"], "Miete");
    }

    #[test]
    fn parse_tool_arguments_accepts_double_encoded_json_string() {
        let raw = serde_json::to_string(r#"{"query": "Miete"}"#).unwrap();
        let value = parse_tool_arguments(&raw).unwrap();
        assert_eq!(value["query"], "Miete");
    }

    #[test]
    fn parse_tool_arguments_rejects_trailing_commas() {
        assert!(parse_tool_arguments(r#"{"query": "Miete",}"#).is_err());
    }

    #[test]
    fn validate_arguments_reports_missing_required_property() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {"query": {"type": "string"}},
            "required": ["query"]
        });
        let err = validate_arguments(&schema, &serde_json::json!({})).unwrap_err();
        assert!(err.contains("query"), "message was: {err}");
    }

    #[test]
    fn validate_arguments_reports_wrong_type_and_out_of_range() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "query": {"type": "string"},
                "limit": {"type": "integer", "minimum": 1, "maximum": 12}
            },
            "required": ["query"]
        });
        let err =
            validate_arguments(&schema, &serde_json::json!({"query": 5, "limit": 50})).unwrap_err();
        assert!(err.contains("query"), "message was: {err}");
        assert!(err.contains("limit"), "message was: {err}");
    }
}
