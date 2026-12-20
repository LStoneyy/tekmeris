//! The agent loop: one call to the model, possibly several tool calls in
//! between, until there is a final answer or the turn gets cut short by
//! a step limit, a cancellation or a hard failure. Kept independent of
//! axum so it can be driven directly from tests.

use std::sync::Arc;

use futures_util::StreamExt;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use tokio_util::sync::CancellationToken;

use crate::db::{new_id, settings, sources};
use crate::harness::citations::{
    extract_labels, normalize_citations, CitationEntry, CitationRegistry,
};
use crate::harness::fallback::{fallback_instructions, parse_fallback_call};
use crate::harness::modes::{self, required_footer, Mode};
use crate::harness::verify::{self, ModelChecker, VerificationReport, VerifyInput};
use crate::llm::probe::ModelCapabilities;
use crate::llm::{ChatMessage, ChatRequest, LlmProvider, Role, StreamEvent};
use crate::state::AppState;
use crate::tools::{Tool, ToolContext, ToolRegistry};

/// How much of a tool's result text is handed to the model. The full
/// text still goes into [`ToolRunRecord::content`] for persistence.
const MAX_TOOL_CONTENT_CHARS: usize = 6000;
/// How many `InvalidArguments` tool results a turn tolerates before it
/// stops offering tools altogether and asks for a final answer instead.
const INVALID_ARGS_RETRY_BUDGET: usize = 2;

pub struct TurnDeps {
    pub state: AppState,
    pub provider: Arc<dyn LlmProvider>,
    pub model_name: String,
    pub capabilities: Option<ModelCapabilities>,
    pub project_id: String,
    pub chat_id: String,
    pub mode: Mode,
    /// Prior user/assistant turns of this chat, text only.
    pub history: Vec<ChatMessage>,
    pub user_content: String,
    pub seeded_citations: Vec<CitationEntry>,
    /// The quicker model used to check the answer's citations once it's
    /// done, if the project has one configured. Falls back to `provider`
    /// / `model_name` when absent.
    pub fast: Option<FastModel>,
}

pub struct FastModel {
    pub provider: Arc<dyn LlmProvider>,
    pub model_name: String,
    pub capabilities: Option<ModelCapabilities>,
}

/// One event out of the loop. Serialises to exactly the payload the SSE
/// endpoint sends under the event name [`AgentEvent::sse_name`].
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum AgentEvent {
    Reasoning {
        text: String,
    },
    Delta {
        text: String,
    },
    ToolStart {
        id: String,
        tool: String,
        arguments: Value,
    },
    ToolResult {
        id: String,
        tool: String,
        status: String,
        summary: String,
        duration_ms: u64,
        citations: Vec<CitationEntry>,
        data: Value,
    },
    AnswerReset {},
    Citations {
        entries: Vec<CitationEntry>,
        used: Vec<String>,
        unknown: Vec<String>,
    },
    Verifying {},
    Verification {
        report: VerificationReport,
    },
}

impl AgentEvent {
    pub fn sse_name(&self) -> &'static str {
        match self {
            AgentEvent::Reasoning { .. } => "reasoning",
            AgentEvent::Delta { .. } => "delta",
            AgentEvent::ToolStart { .. } => "tool_start",
            AgentEvent::ToolResult { .. } => "tool_result",
            AgentEvent::AnswerReset {} => "answer_reset",
            AgentEvent::Citations { .. } => "citations",
            AgentEvent::Verifying {} => "verifying",
            AgentEvent::Verification { .. } => "verification",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TurnStatus {
    Completed,
    Cancelled,
    Failed(String),
    StepLimit,
}

/// One executed tool call, carrying everything the endpoint needs to
/// persist a `tool_runs` row and the compact `tool_calls` summary on the
/// assistant message.
#[derive(Debug, Clone)]
pub struct ToolRunRecord {
    pub id: String,
    pub tool: String,
    pub arguments: Value,
    /// `"ok"` or `"error"`.
    pub status: String,
    pub summary: String,
    /// Full result text (or the German `Fehler: ...` message), not
    /// capped the way the copy fed back to the model is.
    pub content: String,
    pub data: Value,
    pub duration_ms: u64,
}

pub struct TurnOutcome {
    pub content: String,
    pub reasoning: String,
    pub tool_runs: Vec<ToolRunRecord>,
    /// Every citation known to the chat after this turn (seeded ones
    /// included), ordered by label.
    pub citations: Vec<CitationEntry>,
    pub used_labels: Vec<String>,
    pub unknown_labels: Vec<String>,
    pub status: TurnStatus,
    pub verification: Option<VerificationReport>,
}

/// Cuts `text` down to `max_chars`, preferring a paragraph break, and
/// notes that it did so. Used only for what goes back to the model; the
/// persisted record keeps the untouched text.
fn cap_for_model(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let truncated: String = text.chars().take(max_chars).collect();
    let cut = truncated.rfind("\n\n").unwrap_or(truncated.len());
    let head = if cut > 0 {
        &truncated[..cut]
    } else {
        &truncated
    };
    format!("{}\n\n… (gekürzt)", head.trim_end())
}

async fn project_has_ready_source(pool: &sqlx::SqlitePool, project_id: &str) -> bool {
    sources::list_for_project(pool, project_id)
        .await
        .map(|list| list.iter().any(|s| s.status == "ready"))
        .unwrap_or(false)
}

/// Runs one tool call end to end: emits `tool_start`/`tool_result`,
/// builds the record for persistence and the German error text (if any)
/// that gets fed back to the model.
#[allow(clippy::too_many_arguments)]
async fn run_one_tool(
    registry: &ToolRegistry,
    allowed: &[&str],
    ctx: &ToolContext<'_>,
    events: &mpsc::Sender<AgentEvent>,
    id: String,
    name: String,
    raw_arguments: String,
) -> ToolRunRecord {
    let display_args: Value = serde_json::from_str(&raw_arguments)
        .unwrap_or_else(|_| Value::String(raw_arguments.clone()));
    let _ = events
        .send(AgentEvent::ToolStart {
            id: id.clone(),
            tool: name.clone(),
            arguments: display_args,
        })
        .await;

    let exec = registry.execute(allowed, &name, &raw_arguments, ctx).await;

    let (status, summary, content, citations, data) = match &exec.result {
        Ok(output) => (
            "ok".to_string(),
            output.summary.clone(),
            output.content.clone(),
            output.citations.clone(),
            output.data.clone(),
        ),
        Err(err) => {
            let message = format!("Fehler: {err}");
            (
                "error".to_string(),
                message.clone(),
                message,
                Vec::new(),
                Value::Null,
            )
        }
    };

    let _ = events
        .send(AgentEvent::ToolResult {
            id: id.clone(),
            tool: name.clone(),
            status: status.clone(),
            summary: summary.clone(),
            duration_ms: exec.duration_ms,
            citations,
            data: data.clone(),
        })
        .await;

    ToolRunRecord {
        id,
        tool: name,
        arguments: exec.arguments,
        status,
        summary,
        content,
        data,
        duration_ms: exec.duration_ms,
    }
}

fn is_invalid_arguments(record: &ToolRunRecord) -> bool {
    record.status == "error" && record.content.contains("ungültige Argumente")
}

#[derive(Default)]
struct ToolCallAccum {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
}

/// Runs one agent turn: builds the message list, optionally retrieves
/// context up front, then loops model calls and tool calls until there
/// is a final answer (or the turn is cut short).
pub async fn run_turn(
    deps: TurnDeps,
    events: mpsc::Sender<AgentEvent>,
    cancel: CancellationToken,
) -> TurnOutcome {
    let TurnDeps {
        state,
        provider,
        model_name,
        capabilities,
        project_id,
        chat_id,
        mode,
        history,
        user_content,
        seeded_citations,
        fast,
    } = deps;

    let mode_spec = modes::spec(mode);
    let tools: Vec<Arc<dyn Tool>> = state.tools.for_mode(&mode_spec);
    let allowed_names: Vec<&str> = tools.iter().map(|t| t.spec().name).collect();
    let native_tool_calling = capabilities
        .as_ref()
        .map(|c| c.tool_calling)
        .unwrap_or(true);

    let citations = AsyncMutex::new(CitationRegistry::seeded(seeded_citations));

    let system_prompt = if native_tool_calling {
        mode_spec.system_prompt.to_string()
    } else {
        let specs: Vec<_> = tools.iter().map(|t| t.spec()).collect();
        format!(
            "{}\n\n{}",
            mode_spec.system_prompt,
            fallback_instructions(&specs)
        )
    };

    let mut messages: Vec<ChatMessage> = vec![ChatMessage::new(Role::System, system_prompt)];
    messages.extend(history);

    let mut tool_runs: Vec<ToolRunRecord> = Vec::new();
    let mut reasoning_total = String::new();

    macro_rules! bail_cancelled {
        () => {{
            let registry = citations.into_inner();
            return TurnOutcome {
                content: String::new(),
                reasoning: reasoning_total,
                tool_runs,
                citations: registry.entries(),
                used_labels: Vec::new(),
                unknown_labels: Vec::new(),
                status: TurnStatus::Cancelled,
                verification: None,
            };
        }};
    }

    if cancel.is_cancelled() {
        bail_cancelled!();
    }

    if mode_spec.retrieve_first && project_has_ready_source(&state.pool, &project_id).await {
        let ctx = ToolContext {
            state: &state,
            project_id: &project_id,
            chat_id: &chat_id,
            citations: &citations,
        };
        let record = run_one_tool(
            &state.tools,
            &allowed_names,
            &ctx,
            &events,
            new_id(),
            "search_sources".to_string(),
            json!({ "query": user_content }).to_string(),
        )
        .await;
        if record.status == "ok" && !record.content.trim().is_empty() {
            messages.push(ChatMessage::new(
                Role::System,
                format!(
                    "Ausschnitte aus den Projektquellen:\n{}",
                    cap_for_model(&record.content, MAX_TOOL_CONTENT_CHARS)
                ),
            ));
        }
        tool_runs.push(record);
    }

    if cancel.is_cancelled() {
        bail_cancelled!();
    }

    messages.push(ChatMessage::new(Role::User, user_content));

    let mut invalid_arg_failures = 0usize;
    let mut tools_withdrawn = false;
    let mut step_no = 0usize;
    let mut final_text = String::new();
    #[allow(unused_assignments)]
    let mut status = TurnStatus::Completed;

    'outer: loop {
        if cancel.is_cancelled() {
            status = TurnStatus::Cancelled;
            break;
        }
        step_no += 1;
        let over_limit = step_no > mode_spec.max_steps;
        let tools_allowed_this_step = !tools_withdrawn && !over_limit;
        let use_tools_this_step = native_tool_calling && tools_allowed_this_step;

        if over_limit {
            messages.push(ChatMessage::new(
                Role::System,
                "Du hast das Limit an Zwischenschritten erreicht. Antworte jetzt mit dem, was du bisher an Informationen hast, ohne ein weiteres Werkzeug zu benutzen.",
            ));
        }

        let request_tools = if use_tools_this_step {
            Some(ToolRegistry::to_llm_tools(&tools))
        } else {
            None
        };

        let request = ChatRequest {
            model: model_name.clone(),
            messages: messages.clone(),
            tools: request_tools,
            ..Default::default()
        };

        let mut step_text = String::new();
        let mut tool_call_accum: Vec<ToolCallAccum> = Vec::new();
        let mut step_failed: Option<String> = None;

        match provider.chat_stream(request).await {
            Ok(mut inner) => loop {
                tokio::select! {
                    _ = cancel.cancelled() => {
                        status = TurnStatus::Cancelled;
                        final_text = step_text.clone();
                        break 'outer;
                    }
                    next = inner.next() => {
                        match next {
                            Some(Ok(StreamEvent::ReasoningDelta(text))) => {
                                reasoning_total.push_str(&text);
                                let _ = events.send(AgentEvent::Reasoning { text }).await;
                            }
                            Some(Ok(StreamEvent::ContentDelta(text))) => {
                                step_text.push_str(&text);
                                let _ = events.send(AgentEvent::Delta { text }).await;
                            }
                            Some(Ok(StreamEvent::ToolCallDelta { index, id, name, arguments_delta })) => {
                                while tool_call_accum.len() <= index {
                                    tool_call_accum.push(ToolCallAccum::default());
                                }
                                let entry = &mut tool_call_accum[index];
                                if id.is_some() { entry.id = id; }
                                if name.is_some() { entry.name = name; }
                                entry.arguments.push_str(&arguments_delta);
                            }
                            Some(Ok(StreamEvent::Done { .. })) => {}
                            Some(Err(e)) => {
                                step_failed = Some(e.to_string());
                                break;
                            }
                            None => break,
                        }
                    }
                }
            },
            Err(e) => {
                step_failed = Some(e.to_string());
            }
        }

        if let Some(message) = step_failed {
            final_text = step_text;
            status = TurnStatus::Failed(message);
            break;
        }

        let has_tool_calls = use_tools_this_step
            && tool_call_accum
                .iter()
                .any(|c| c.name.as_deref().is_some_and(|n| !n.is_empty()));

        if has_tool_calls {
            let _ = events.send(AgentEvent::AnswerReset {}).await;
            messages.push(ChatMessage::new(
                Role::Assistant,
                "(Werkzeugaufruf, siehe Ergebnisse unten.)",
            ));
            for call in tool_call_accum {
                let Some(name) = call.name.filter(|n| !n.is_empty()) else {
                    continue;
                };
                if cancel.is_cancelled() {
                    status = TurnStatus::Cancelled;
                    break 'outer;
                }
                let id = call.id.unwrap_or_else(new_id);
                let ctx = ToolContext {
                    state: &state,
                    project_id: &project_id,
                    chat_id: &chat_id,
                    citations: &citations,
                };
                let record = run_one_tool(
                    &state.tools,
                    &allowed_names,
                    &ctx,
                    &events,
                    id.clone(),
                    name.clone(),
                    call.arguments,
                )
                .await;
                if is_invalid_arguments(&record) {
                    invalid_arg_failures += 1;
                }
                let mut tool_message = ChatMessage::new(
                    Role::Tool,
                    cap_for_model(&record.content, MAX_TOOL_CONTENT_CHARS),
                );
                tool_message.tool_call_id = Some(id);
                tool_message.name = Some(name);
                messages.push(tool_message);
                tool_runs.push(record);
            }
            if invalid_arg_failures >= INVALID_ARGS_RETRY_BUDGET && !tools_withdrawn {
                tools_withdrawn = true;
                messages.push(ChatMessage::new(
                    Role::System,
                    "Die Werkzeugaufrufe waren wiederholt ungültig. Antworte jetzt mit dem, was du bisher an Informationen hast, ohne ein weiteres Werkzeug zu benutzen.",
                ));
            }
            continue;
        }

        if !native_tool_calling && tools_allowed_this_step {
            if let Some(call) = parse_fallback_call(&step_text) {
                let _ = events.send(AgentEvent::AnswerReset {}).await;
                if cancel.is_cancelled() {
                    status = TurnStatus::Cancelled;
                    break;
                }
                let ctx = ToolContext {
                    state: &state,
                    project_id: &project_id,
                    chat_id: &chat_id,
                    citations: &citations,
                };
                let id = new_id();
                let record = run_one_tool(
                    &state.tools,
                    &allowed_names,
                    &ctx,
                    &events,
                    id,
                    call.name.clone(),
                    call.arguments_json,
                )
                .await;
                if is_invalid_arguments(&record) {
                    invalid_arg_failures += 1;
                }
                let assistant_text = if call.preceding_text.trim().is_empty() {
                    format!("(Werkzeugaufruf: {})", call.name)
                } else {
                    call.preceding_text
                };
                messages.push(ChatMessage::new(Role::Assistant, assistant_text));
                messages.push(ChatMessage::new(
                    Role::User,
                    format!(
                        "Ergebnis von {}:\n{}",
                        call.name,
                        cap_for_model(&record.content, MAX_TOOL_CONTENT_CHARS)
                    ),
                ));
                tool_runs.push(record);
                if invalid_arg_failures >= INVALID_ARGS_RETRY_BUDGET && !tools_withdrawn {
                    tools_withdrawn = true;
                    messages.push(ChatMessage::new(
                        Role::System,
                        "Die Werkzeugaufrufe waren wiederholt ungültig. Antworte jetzt mit dem, was du bisher an Informationen hast, ohne ein weiteres Werkzeug zu benutzen.",
                    ));
                }
                continue;
            }
        }

        final_text = step_text;
        status = if over_limit && final_text.trim().is_empty() {
            TurnStatus::StepLimit
        } else {
            TurnStatus::Completed
        };
        break;
    }

    let registry = citations.into_inner();
    let citation_entries = registry.entries();

    let (content, used_labels, unknown_labels) =
        if matches!(status, TurnStatus::Completed | TurnStatus::StepLimit) {
            let mut normalized = normalize_citations(&final_text, &registry);
            if let Some(footer) = required_footer(mode) {
                if !normalized.text.contains(footer) {
                    if !normalized.text.trim().is_empty() {
                        normalized.text.push_str("\n\n");
                    }
                    normalized.text.push_str(footer);
                }
            }
            let _ = events
                .send(AgentEvent::Citations {
                    entries: citation_entries.clone(),
                    used: normalized.used.clone(),
                    unknown: normalized.unknown.clone(),
                })
                .await;
            (normalized.text, normalized.used, normalized.unknown)
        } else {
            (final_text, Vec::new(), Vec::new())
        };

    let mut verification: Option<VerificationReport> = None;
    if matches!(status, TurnStatus::Completed | TurnStatus::StepLimit)
        && verification_enabled(&state).await
        && verify::has_checkable_claims(&content, mode, citation_entries.is_empty())
    {
        let _ = events.send(AgentEvent::Verifying {}).await;
        let chunk_ids: Vec<String> = extract_labels(&content)
            .into_iter()
            .filter_map(|label| {
                citation_entries
                    .iter()
                    .find(|e| e.label == label)
                    .map(|e| e.chunk_id.clone())
            })
            .collect();
        let chunk_texts = match sources::chunk_texts_by_ids(&state.pool, &chunk_ids).await {
            Ok(map) => map,
            Err(err) => {
                tracing::warn!("verification: could not load chunk texts: {err}");
                std::collections::HashMap::new()
            }
        };
        let checker = build_checker(&provider, &model_name, capabilities.as_ref(), fast.as_ref());
        let report = verify::verify_answer(VerifyInput {
            answer: &content,
            mode,
            entries: &citation_entries,
            chunk_texts: &chunk_texts,
            checker: Some(checker),
            reranker: state.reranker.clone(),
        })
        .await;
        let _ = events
            .send(AgentEvent::Verification {
                report: report.clone(),
            })
            .await;
        verification = Some(report);
    }

    TurnOutcome {
        content,
        reasoning: reasoning_total,
        tool_runs,
        citations: citation_entries,
        used_labels,
        unknown_labels,
        status,
        verification,
    }
}

/// Reads the `verification.enabled` setting; defaults to on, including
/// when the settings table can't be read.
async fn verification_enabled(state: &AppState) -> bool {
    match settings::get_all(&state.pool).await {
        Ok(map) => map.get("verification.enabled") != Some(&Value::Bool(false)),
        Err(err) => {
            tracing::warn!("verification: could not load settings: {err}");
            true
        }
    }
}

/// Picks the model that checks citations after the answer is done: the
/// project's configured fast model if there is one, the main model
/// otherwise.
fn build_checker(
    provider: &Arc<dyn LlmProvider>,
    model_name: &str,
    capabilities: Option<&ModelCapabilities>,
    fast: Option<&FastModel>,
) -> ModelChecker {
    match fast {
        Some(fast) => ModelChecker {
            provider: fast.provider.clone(),
            model: fast.model_name.clone(),
            json_schema: fast
                .capabilities
                .as_ref()
                .or(capabilities)
                .map(|c| c.json_schema)
                .unwrap_or(false),
        },
        None => ModelChecker {
            provider: provider.clone(),
            model: model_name.to_string(),
            json_schema: capabilities.map(|c| c.json_schema).unwrap_or(false),
        },
    }
}
