use std::convert::Infallible;
use std::str::FromStr;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::db::messages::{self, MessageRecord};
use crate::db::{chats, models, new_id, projects, providers, tool_runs as tool_runs_db, DbResult};
use crate::error::{ApiError, ApiResult};
use crate::harness::agent::{
    self, AgentEvent, FastModel, ToolRunRecord, TurnDeps, TurnOutcome, TurnStatus,
};
use crate::harness::citations::CitationEntry;
use crate::harness::modes::Mode;
use crate::llm::probe::ModelCapabilities;
use crate::llm::{ChatMessage, Role};
use crate::state::AppState;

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
        }
    }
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
    Ok(Json(records.into_iter().map(Into::into).collect()))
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
        let guard = state.running_turns.lock().unwrap();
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
fn seeded_citations_from(records: &[MessageRecord]) -> Vec<CitationEntry> {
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

fn sse_event(name: &str, payload: Value) -> Event {
    Event::default().event(name).json_data(payload).unwrap()
}

fn tool_calls_json(tool_runs: &[ToolRunRecord]) -> Option<Value> {
    if tool_runs.is_empty() {
        return None;
    }
    Some(json!(tool_runs
        .iter()
        .map(|r| json!({
            "id": r.id,
            "tool": r.tool,
            "arguments": r.arguments,
            "status": r.status,
            "summary": r.summary,
            "duration_ms": r.duration_ms,
        }))
        .collect::<Vec<_>>()))
}

/// Caps a stored tool result at `max_chars`, used only for `tool_runs.output`
/// so one run-away tool response can't blow out the database row.
fn cap_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let truncated: String = text.chars().take(max_chars).collect();
    format!("{truncated}… (gekürzt)")
}

async fn persist_assistant_message(
    pool: &SqlitePool,
    chat_id: &str,
    model_id: &str,
    outcome: &TurnOutcome,
) -> DbResult<MessageRecord> {
    let tool_calls_value = tool_calls_json(&outcome.tool_runs);
    let mut citations_value = json!({
        "entries": outcome.citations,
        "used": outcome.used_labels,
        "unknown": outcome.unknown_labels,
    });
    if let Some(report) = &outcome.verification {
        citations_value["verification"] = serde_json::to_value(report).unwrap_or(Value::Null);
    }
    messages::create(
        pool,
        chat_id,
        "assistant",
        &outcome.content,
        if outcome.reasoning.is_empty() {
            None
        } else {
            Some(outcome.reasoning.as_str())
        },
        tool_calls_value.as_ref(),
        Some(&citations_value),
        Some(model_id),
    )
    .await
}

async fn persist_tool_runs(pool: &SqlitePool, message_id: &str, tool_runs: &[ToolRunRecord]) {
    const MAX_STORED_OUTPUT_CHARS: usize = 20_000;
    for run in tool_runs {
        let output_value = json!({
            "summary": run.summary,
            "content": cap_chars(&run.content, MAX_STORED_OUTPUT_CHARS),
            "data": run.data,
        });
        let _ = tool_runs_db::create(
            pool,
            message_id,
            &run.tool,
            Some(&run.arguments),
            Some(&output_value),
            Some(run.duration_ms as i64),
            &run.status,
        )
        .await;
    }
}

/// Removes this chat's entry from `running_turns` once the turn's task
/// ends, including on panic.
struct RunningTurnGuard {
    chat_id: String,
    map: std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<String, tokio_util::sync::CancellationToken>>,
    >,
}

impl Drop for RunningTurnGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.map.lock() {
            guard.remove(&self.chat_id);
        }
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

    let history_for_agent = history_messages(&history);
    let seeded_citations = seeded_citations_from(&history);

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
        let mut guard = state.running_turns.lock().unwrap();
        if guard.contains_key(&chat_id) {
            return Err(ApiError::TurnInProgress);
        }
        guard.insert(chat_id.clone(), cancel_token.clone());
    }

    let turn_deps = TurnDeps {
        state: state.clone(),
        provider,
        model_name,
        capabilities,
        project_id: project.id.clone(),
        chat_id: chat_id.clone(),
        mode,
        history: history_for_agent,
        user_content: body.content.clone(),
        seeded_citations,
        fast,
    };

    // The turn runs to completion in a detached task, not in the SSE
    // generator below: if the client drops the response (closes the tab,
    // navigates away, ...) the generator stops being polled, but this
    // task keeps running and still saves whatever was produced. The
    // generator only forwards whatever comes out of the channel; sending
    // on it never blocks the task on a gone receiver since `send` fails
    // immediately once dropped.
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Event>(64);

    let running_turns = state.running_turns.clone();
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

        let (agent_tx, mut agent_rx) = tokio::sync::mpsc::channel::<AgentEvent>(64);
        let forward_tx = tx.clone();
        let forward_task = tokio::spawn(async move {
            while let Some(event) = agent_rx.recv().await {
                let name = event.sse_name();
                let payload = serde_json::to_value(&event).unwrap_or(Value::Null);
                let _ = forward_tx.send(sse_event(name, payload)).await;
            }
        });

        let outcome = agent::run_turn(turn_deps, agent_tx, cancel_token).await;
        let _ = forward_task.await;

        let has_partial = !outcome.content.trim().is_empty() || !outcome.tool_runs.is_empty();

        match &outcome.status {
            TurnStatus::Completed | TurnStatus::StepLimit => {
                match persist_assistant_message(&pool, &chat_id, &model_id_owned, &outcome).await {
                    Ok(message) => {
                        persist_tool_runs(&pool, &message.id, &outcome.tool_runs).await;
                        let _ = tx
                            .send(sse_event(
                                "done",
                                json!({ "message": MessageResponse::from(message) }),
                            ))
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
                            let _ = tx
                                .send(sse_event(
                                    "done",
                                    json!({ "message": MessageResponse::from(message) }),
                                ))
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
