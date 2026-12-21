//! Tools the agent loop can hand to the model: a name, a description, a
//! JSON Schema for its arguments, and the actual call. Every tool gets a
//! [`ToolContext`] with everything it needs (state, project/chat scope,
//! the chat's citation registry) instead of reaching for globals.

pub mod add_law;
pub mod create_flashcards;
pub mod create_note;
pub mod create_quiz;
pub mod documents;
pub mod fetch_open_access_pdf;
pub mod legal_get_case;
pub mod legal_search_cases;
pub mod literature_search;
pub mod registry;
pub mod search_laws;
pub mod search_sources;
pub mod web_fetch;
pub mod web_search;
pub mod zotero_bibliography;
pub mod zotero_get_item;
pub mod zotero_get_pdf;
pub mod zotero_search;

pub use registry::{ToolExecution, ToolRegistry};

use async_trait::async_trait;
use tokio::sync::Mutex;

use crate::harness::citations::{CitationEntry, CitationRegistry};
use crate::state::AppState;

#[derive(Debug, Clone)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: String,
    /// JSON Schema object describing the arguments this tool accepts.
    pub parameters: serde_json::Value,
}

pub struct ToolContext<'a> {
    pub state: &'a AppState,
    pub project_id: &'a str,
    pub chat_id: &'a str,
    pub citations: &'a Mutex<CitationRegistry>,
}

#[derive(Debug, Clone, Default)]
pub struct ToolOutput {
    /// What the model sees as the tool's result.
    pub content: String,
    /// One short German line describing the call, for the tool-call UI
    /// card.
    pub summary: String,
    /// Citations this call introduced or reused, so the caller can merge
    /// them into the message's citation list.
    pub citations: Vec<CitationEntry>,
    /// Structured payload for the UI (e.g. the raw hits), independent of
    /// `content`.
    pub data: serde_json::Value,
}

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("ungültige Argumente: {0}")]
    InvalidArguments(String),
    #[error("{0}")]
    Failed(String),
    #[error("Werkzeug „{0}“ ist in diesem Modus nicht erlaubt")]
    NotAllowed(String),
}

/// A single tool. Object-safe so it can be stored as `Arc<dyn Tool>` in
/// the registry.
#[async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;
    async fn call(
        &self,
        ctx: &ToolContext<'_>,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError>;
}
