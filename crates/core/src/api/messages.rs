use std::convert::Infallible;
use std::str::FromStr;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use futures::FutureExt;
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::api::util::{
    created_assets_from_tool_runs, link_created_assets, persist_assistant_message,
    persist_tool_runs, sse_event, RunningTurnGuard,
};
use crate::db::assets as assets_db;
use crate::db::messages::{self, MessageRecord};
use crate::db::{chats, models, new_id, projects, providers, tool_runs as tool_runs_db, DbResult};
use crate::error::{ApiError, ApiResult};
use crate::harness::agent::{self, AgentEvent, FastModel, TurnDeps, TurnStatus};
use crate::harness::budget::{select_history_window, Budget};
use crate::harness::citations::CitationEntry;
use crate::harness::modes::Mode;
use crate::llm::probe::ModelCapabilities;
use crate::llm::{ChatMessage, ChatRequest, LlmProvider, Role};
use crate::state::AppState;

/// System prompt for the one-off call that condenses messages falling out
/// of the verbatim history window into the chat's running summary.
const SUMMARY_SYSTEM_PROMPT: &str = "Du fasst einen Gesprächsverlauf sachlich zusammen.";
const SUMMARY_INSTRUCTION: &str = "Fasse in höchstens 200 Wörtern zusammen. Behalte Namen, Zahlen, Entscheidungen, offene Fragen und Belegmarken wie [S3] unverändert bei. Keine Einleitung.";
/// How much of each folded-in message's text goes into the summary
/// prompt; kept well under the fast model's own context.
const SUMMARY_MESSAGE_CHARS: usize = 2000;

#[derive(Debug, Clone, Serialize)]
pub struct MessageResponse {
    pub id: String,
    pub chat_id: String,
    pub role: String,
    pub content: String,
    pub reasoning: Option<String>,
    pub tool_calls: Option<Value>,
    pub citations: Option<Value>,
    pub model_id: Option<String>,
    pub created_at: String,
    /// Document asset versions a recipe created for this message, if
    /// any. Always empty for a message that didn't come out of a
    /// document-producing recipe; filled in by [`attach_assets`].
    pub assets: Vec<MessageAsset>,
}

/// One document asset version shown on the chat message that created
/// it. Mirrors [`crate::harness::agent::AgentEvent::Asset`], which is
/// what the SSE stream sends for the same version as soon as it exists,
/// before the message itself is persisted.
#[derive(Debug, Clone, Serialize)]
pub struct MessageAsset {
    pub asset_id: String,
    pub version: i64,
    pub kind: String,
    pub title: String,
    pub status: String,
}

impl From<MessageRecord> for MessageResponse {
    fn from(r: MessageRecord) -> Self {
        Self {
            id: r.id,
            chat_id: r.chat_id,
            role: r.role,
            content: r.content,
            reasoning: r.reasoning,
            tool_calls: r.tool_calls,
            citations: r.citations,
            model_id: r.model_id,
            created_at: r.created_at,
            assets: Vec::new(),
        }
    }
}

/// Fills in every response's `assets` field with one query for the
/// whole slice, rather than one per message.
pub(crate) async fn attach_assets(
    pool: &SqlitePool,
    responses: &mut [MessageResponse],
) -> DbResult<()> {
    let ids: Vec<String> = responses.iter().map(|m| m.id.clone()).collect();
    let rows = assets_db::list_versions_for_messages(pool, &ids).await?;
    let mut by_message: std::collections::HashMap<String, Vec<MessageAsset>> =
        std::collections::HashMap::new();
    for row in rows {
        if let Some(message_id) = row.version.created_by_message_id.clone() {
            by_message
                .entry(message_id)
                .or_default()
                .push(MessageAsset {
                    asset_id: row.version.asset_id,
                    version: row.version.version,
                    kind: row.kind,
                    title: row.title,
                    status: row.version.status,
                });
        }
    }
    for response in responses.iter_mut() {
        if let Some(found) = by_message.remove(&response.id) {
            response.assets = found;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolRunResponse {
    pub id: String,
    pub message_id: String,
    pub tool: String,
    pub input: Option<Value>,
    pub output: Option<Value>,
    pub duration_ms: Option<i64>,
    pub status: String,
    pub created_at: String,
}

impl From<tool_runs_db::ToolRunRecord> for ToolRunResponse {
    fn from(r: tool_runs_db::ToolRunRecord) -> Self {
        Self {
            id: r.id,
            message_id: r.message_id,
            tool: r.tool,
            input: r.input,
            output: r.output,
            duration_ms: r.duration_ms,
            status: r.status,
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateMessageRequest {
    pub content: String,
    #[serde(default)]
    pub model_id: Option<String>,
}

pub async fn list(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
) -> ApiResult<Json<Vec<MessageResponse>>> {
    chats::get(&state.pool, &chat_id).await?;
    let records = messages::list_for_chat(&state.pool, &chat_id).await?;
    let mut responses: Vec<MessageResponse> = records.into_iter().map(Into::into).collect();
    attach_assets(&state.pool, &mut responses).await?;
    Ok(Json(responses))
}

pub async fn tool_runs(
    State(state): State<AppState>,
    Path(message_id): Path<String>,
) -> ApiResult<Json<Vec<ToolRunResponse>>> {
    messages::get(&state.pool, &message_id).await?;
    let records = tool_runs_db::list_for_message(&state.pool, &message_id).await?;
    Ok(Json(records.into_iter().map(Into::into).collect()))
}

/// Cancels the turn currently running for `chat_id`, if any. 404 when
/// nothing is running (already finished, or never started).
pub async fn cancel(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
) -> ApiResult<StatusCode> {
    chats::get(&state.pool, &chat_id).await?;
    let token = {
        let guard = state
            .running_turns
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.get(&chat_id).cloned()
    };
    match token {
        Some(token) => {
            token.cancel();
            Ok(StatusCode::NO_CONTENT)
        }
        None => Err(ApiError::NotFound(
            "kein laufender Durchgang für diesen Chat".into(),
        )),
    }
}

/// Derives a chat title from the first user message: first ~60 characters,
/// trimmed at a word boundary.
pub(crate) fn derive_title(content: &str) -> String {
    const MAX_LEN: usize = 60;
    let trimmed = content.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= MAX_LEN {
        return trimmed.to_string();
    }
    let mut end = MAX_LEN;
    while end > 0 && !chars[end - 1].is_whitespace() {
        end -= 1;
    }
    if end == 0 {
        end = MAX_LEN;
    }
    chars[..end].iter().collect::<String>().trim().to_string()
}

fn role_from_str(role: &str) -> Role {
    match role {
        "system" => Role::System,
        "assistant" => Role::Assistant,
        "tool" => Role::Tool,
        _ => Role::User,
    }
}

/// The prior turns of a chat the agent loop gets as history: user and
/// assistant messages only, text as stored, empty ones skipped.
fn history_messages(records: &[MessageRecord]) -> Vec<ChatMessage> {
    records
        .iter()
        .filter(|r| r.role == "user" || r.role == "assistant")
        .filter(|r| !r.content.trim().is_empty())
        .map(|r| ChatMessage::new(role_from_str(&r.role), r.content.clone()))
        .collect()
}

/// Every citation an earlier assistant message in this chat already
/// introduced, so labels stay stable across turns.
pub(crate) fn seeded_citations_from(records: &[MessageRecord]) -> Vec<CitationEntry> {
    let mut by_label: std::collections::HashMap<String, CitationEntry> =
        std::collections::HashMap::new();
    for record in records {
        if record.role != "assistant" {
            continue;
        }
        let Some(citations) = &record.citations else {
            continue;
        };
        let Some(entries) = citations.get("entries").and_then(|v| v.as_array()) else {
            continue;
        };
        for entry_value in entries {
            if let Ok(entry) = serde_json::from_value::<CitationEntry>(entry_value.clone()) {
                by_label.entry(entry.label.clone()).or_insert(entry);
            }
        }
    }
    by_label.into_values().collect()
}

/// What's left to hand the agent loop after folding whatever fell out of
/// the verbatim window into the chat's running summary (or not, if none
/// fell out, or the attempt failed).
struct HistorySummary {
    kept_history: Vec<ChatMessage>,
    summary: Option<String>,
}

/// Figures out how much of `history` still fits verbatim under `budget`,
/// and - for whatever doesn't - folds it into the chat's running summary
/// with one non-streaming call to the fast model (falling back to the
/// main one). Failures here are logged and otherwise swallowed: the turn
/// just proceeds without the messages that fell out.
#[allow(clippy::too_many_arguments)]
async fn summarize_fallen_out_history(
    pool: &SqlitePool,
    chat_id: &str,
    history: Vec<MessageRecord>,
    existing_summary: Option<String>,
    existing_summary_until: Option<String>,
    budget: crate::harness::budget::Budget,
    provider: &Arc<dyn LlmProvider>,
    model_name: &str,
    fast: &Option<FastModel>,
    tx: &tokio::sync::mpsc::Sender<Event>,
) -> HistorySummary {
    let chat_history: Vec<MessageRecord> = history
        .into_iter()
        .filter(|r| r.role == "user" || r.role == "assistant")
        .filter(|r| !r.content.trim().is_empty())
        .collect();
    let chat_messages: Vec<ChatMessage> = history_messages(&chat_history);

    let split = select_history_window(&chat_messages, budget.history_tokens);
    let mut summary = existing_summary.clone();

    if split.kept_from > 0 {
        let dropped = &chat_history[..split.kept_from];
        let new_from = match &existing_summary_until {
            Some(until_id) => dropped
                .iter()
                .position(|r| &r.id == until_id)
                .map(|i| i + 1)
                .unwrap_or(0),
            None => 0,
        };
        let new_messages = &dropped[new_from..];

        if !new_messages.is_empty() {
            let _ = tx.send(sse_event("summarizing", json!({}))).await;

            let mut prompt = String::new();
            if let Some(prev) = &existing_summary {
                prompt.push_str(prev);
                prompt.push_str("\n\n");
            }
            for m in new_messages {
                let label = if m.role == "user" {
                    "Nutzer"
                } else {
                    "Assistent"
                };
                let capped: String = m.content.chars().take(SUMMARY_MESSAGE_CHARS).collect();
                prompt.push_str(&format!("{label}: {capped}\n"));
            }
            prompt.push('\n');
            prompt.push_str(SUMMARY_INSTRUCTION);

            let (sum_provider, sum_model): (Arc<dyn LlmProvider>, String) = match fast {
                Some(f) => (f.provider.clone(), f.model_name.clone()),
                None => (provider.clone(), model_name.to_string()),
            };

            let request = ChatRequest {
                model: sum_model,
                messages: vec![
                    ChatMessage::new(Role::System, SUMMARY_SYSTEM_PROMPT),
                    ChatMessage::new(Role::User, prompt),
                ],
                tools: None,
                response_format: None,
                temperature: Some(0.2),
                max_tokens: Some(500),
            };

            match sum_provider.chat(request).await {
                Ok(resp) if !resp.content.trim().is_empty() => {
                    let until_id = new_messages.last().unwrap().id.clone();
                    let text = resp.content.trim().to_string();
                    match chats::set_summary(pool, chat_id, &text, &until_id).await {
                        Ok(_) => summary = Some(text),
                        Err(err) => {
                            tracing::warn!(
                                "Zusammenfassung konnte nicht gespeichert werden: {err}"
                            );
                        }
                    }
                }
                Ok(_) => tracing::warn!("Zusammenfassung des Modells kam leer zurück"),
                Err(err) => {
                    tracing::warn!("Zusammenfassung des Gesprächsverlaufs fehlgeschlagen: {err}")
                }
            }
        }
    }

    HistorySummary {
        kept_history: chat_messages[split.kept_from..].to_vec(),
        summary,
    }
}

pub async fn create(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Json(body): Json<CreateMessageRequest>,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let chat = chats::get(&state.pool, &chat_id).await?;
    let project = projects::get(&state.pool, &chat.project_id).await?;

    let model_id = match &body.model_id {
        Some(id) => id.clone(),
        None => project.main_model_id.clone().ok_or_else(|| {
            ApiError::UnprocessableEntity(
                "no model configured: set model_id or the project's main_model_id".into(),
            )
        })?,
    };
    let model = models::get(&state.pool, &model_id).await?;
    let provider_record = providers::get(&state.pool, &model.provider_id).await?;
    let provider = (state.provider_factory)(&provider_record);

    let history = messages::list_for_chat(&state.pool, &chat_id).await?;
    let is_first_message = history.is_empty();

    let seeded_citations = seeded_citations_from(&history);
    let existing_summary = chat.summary.clone();
    let existing_summary_until = chat.summary_until.clone();

    let user_message = messages::create(
        &state.pool,
        &chat_id,
        "user",
        &body.content,
        None,
        None,
        None,
        None,
    )
    .await?;

    if is_first_message {
        let title = derive_title(&body.content);
        if !title.is_empty() {
            chats::set_title(&state.pool, &chat_id, &title).await?;
        }
    }

    let assistant_message_id = new_id();
    let user_message_response = MessageResponse::from(user_message);
    let pool = state.pool.clone();
    let model_name = model.name.clone();
    let model_id_owned = model.id.clone();
    let mode = Mode::from_str(&project.mode).unwrap_or(Mode::General);
    let capabilities: Option<ModelCapabilities> = model
        .capabilities
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let context_len: Option<i64> = model.context_len.or_else(|| {
        capabilities
            .as_ref()
            .and_then(|c| c.context_len)
            .map(i64::from)
    });

    let fast = match &project.fast_model_id {
        Some(fast_model_id) => {
            let fast_model = models::get(&state.pool, fast_model_id).await.ok();
            match fast_model {
                Some(fast_model) => {
                    let fast_provider_record = providers::get(&state.pool, &fast_model.provider_id)
                        .await
                        .ok();
                    fast_provider_record.map(|record| FastModel {
                        provider: (state.provider_factory)(&record),
                        model_name: fast_model.name.clone(),
                        capabilities: fast_model
                            .capabilities
                            .as_ref()
                            .and_then(|v| serde_json::from_value(v.clone()).ok()),
                    })
                }
                None => None,
            }
        }
        None => None,
    };

    let cancel_token = tokio_util::sync::CancellationToken::new();
    {
        let mut guard = state
            .running_turns
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.contains_key(&chat_id) {
            return Err(ApiError::TurnInProgress);
        }
        guard.insert(chat_id.clone(), cancel_token.clone());
    }

    // The turn runs to completion in a detached task, not in the SSE
    // generator below: if the client drops the response (closes the tab,
    // navigates away, ...) the generator stops being polled, but this
    // task keeps running and still saves whatever was produced. The
    // generator only forwards whatever comes out of the channel; sending
    // on it never blocks the task on a gone receiver since `send` fails
    // immediately once dropped.
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Event>(64);

    let running_turns = state.running_turns.clone();
    let state_for_turn = state.clone();
    let user_content = body.content.clone();
    let project_id = project.id.clone();
    tokio::spawn(async move {
        let _guard = RunningTurnGuard {
            chat_id: chat_id.clone(),
            map: running_turns,
        };

        let _ = tx
            .send(sse_event(
                "message_start",
                json!({
                    "user_message": user_message_response,
                    "assistant_message_id": assistant_message_id,
                }),
            ))
            .await;

        let history_summary = summarize_fallen_out_history(
            &pool,
            &chat_id,
            history,
            existing_summary,
            existing_summary_until,
            Budget::for_context(context_len),
            &provider,
            &model_name,
            &fast,
            &tx,
        )
        .await;
        let history_for_agent = history_summary.kept_history;

        let (agent_tx, mut agent_rx) = tokio::sync::mpsc::channel::<AgentEvent>(64);
        let forward_tx = tx.clone();
        let forward_task = tokio::spawn(async move {
            while let Some(event) = agent_rx.recv().await {
                let name = event.sse_name();
                let payload = serde_json::to_value(&event).unwrap_or(Value::Null);
                let _ = forward_tx.send(sse_event(name, payload)).await;
            }
        });

        let turn_deps = TurnDeps {
            state: state_for_turn,
            provider,
            model_name,
            capabilities,
            project_id,
            chat_id: chat_id.clone(),
            mode,
            history: history_for_agent,
            user_content,
            seeded_citations,
            fast,
            context_len,
            history_summary: history_summary.summary,
        };

        let turn_result =
            std::panic::AssertUnwindSafe(agent::run_turn(turn_deps, agent_tx, cancel_token))
                .catch_unwind()
                .await;
        let _ = forward_task.await;

        let outcome = match turn_result {
            Ok(outcome) => outcome,
            Err(_panic) => {
                tracing::error!(chat_id, "run_turn panicked");
                let _ = tx
                    .send(sse_event(
                        "error",
                        json!({
                            "code": "internal_error",
                            "message": "Beim Verarbeiten der Antwort ist ein unerwarteter Fehler aufgetreten.",
                        }),
                    ))
                    .await;
                return;
            }
        };

        let has_partial = !outcome.content.trim().is_empty() || !outcome.tool_runs.is_empty();

        match &outcome.status {
            TurnStatus::Completed | TurnStatus::StepLimit => {
                match persist_assistant_message(&pool, &chat_id, &model_id_owned, &outcome).await {
                    Ok(message) => {
                        persist_tool_runs(&pool, &message.id, &outcome.tool_runs).await;
                        let created_assets = created_assets_from_tool_runs(&outcome.tool_runs);
                        link_created_assets(&pool, &created_assets, &message.id).await;
                        let mut response = MessageResponse::from(message);
                        if let Err(err) =
                            attach_assets(&pool, std::slice::from_mut(&mut response)).await
                        {
                            tracing::warn!(
                                error = %err,
                                "failed to attach assets to message response"
                            );
                        }
                        let _ = tx
                            .send(sse_event("done", json!({ "message": response })))
                            .await;
                    }
                    Err(db_err) => {
                        let _ = tx
                            .send(sse_event(
                                "error",
                                json!({ "code": "internal_error", "message": db_err.to_string() }),
                            ))
                            .await;
                    }
                }
            }
            TurnStatus::Cancelled => {
                if has_partial {
                    match persist_assistant_message(&pool, &chat_id, &model_id_owned, &outcome)
                        .await
                    {
                        Ok(message) => {
                            persist_tool_runs(&pool, &message.id, &outcome.tool_runs).await;
                            let created_assets = created_assets_from_tool_runs(&outcome.tool_runs);
                            link_created_assets(&pool, &created_assets, &message.id).await;
                            let mut response = MessageResponse::from(message);
                            if let Err(err) =
                                attach_assets(&pool, std::slice::from_mut(&mut response)).await
                            {
                                tracing::warn!(
                                    error = %err,
                                    "failed to attach assets to message response"
                                );
                            }
                            let _ = tx
                                .send(sse_event("done", json!({ "message": response })))
                                .await;
                        }
                        Err(db_err) => {
                            let _ = tx
                                .send(sse_event(
                                    "error",
                                    json!({ "code": "internal_error", "message": db_err.to_string() }),
                                ))
                                .await;
                        }
                    }
                } else {
                    let _ = tx
                        .send(sse_event("done", json!({ "message": Value::Null })))
                        .await;
                }
            }
            TurnStatus::Failed(message) => {
                if has_partial {
                    if let Ok(persisted) =
                        persist_assistant_message(&pool, &chat_id, &model_id_owned, &outcome).await
                    {
                        persist_tool_runs(&pool, &persisted.id, &outcome.tool_runs).await;
                        let created_assets = created_assets_from_tool_runs(&outcome.tool_runs);
                        link_created_assets(&pool, &created_assets, &persisted.id).await;
                    }
                }
                let _ = tx
                    .send(sse_event(
                        "error",
                        json!({ "code": "provider_error", "message": message.clone() }),
                    ))
                    .await;
            }
        }
    });

    let stream = async_stream::stream! {
        while let Some(event) = rx.recv().await {
            yield Ok::<Event, Infallible>(event);
        }
    };

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_short_content_untouched() {
        assert_eq!(derive_title("hello world"), "hello world");
    }

    #[test]
    fn trims_long_content_at_word_boundary() {
        let content =
            "This is a fairly long first message that should be trimmed nicely at a boundary";
        let title = derive_title(content);
        assert!(title.chars().count() <= 60);
        assert!(!title.ends_with(' '));
        assert!(content.starts_with(&title));
    }

    #[test]
    fn hard_cuts_when_no_whitespace_found() {
        let content = "a".repeat(100);
        let title = derive_title(&content);
        assert_eq!(title.chars().count(), 60);
    }

    #[test]
    fn handles_german_umlauts_and_multibyte_chars_near_the_cut() {
        // 59 ASCII chars, then a multi-byte umlaut right at the cut point,
        // then more text: the cut must land on a char boundary, never
        // inside the UTF-8 encoding of "ü".
        let content = format!(
            "{}ündlich wird das Testen heute Nachmittag ganz genau geprüft",
            "a".repeat(59)
        );
        let title = derive_title(&content);
        assert!(title.chars().count() <= 60);
        assert!(content.starts_with(&title));
        assert!(String::from_utf8(title.into_bytes()).is_ok());
    }

    #[test]
    fn history_messages_skips_empty_and_non_chat_roles() {
        let records = vec![
            MessageRecord {
                id: "1".into(),
                chat_id: "c".into(),
                role: "user".into(),
                content: "hallo".into(),
                reasoning: None,
                tool_calls: None,
                citations: None,
                model_id: None,
                created_at: "now".into(),
            },
            MessageRecord {
                id: "2".into(),
                chat_id: "c".into(),
                role: "assistant".into(),
                content: "  ".into(),
                reasoning: None,
                tool_calls: None,
                citations: None,
                model_id: None,
                created_at: "now".into(),
            },
        ];
        let history = history_messages(&records);
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].content, "hallo");
    }
}
