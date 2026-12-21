use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::response::sse::Event;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

use crate::db::messages::{self, MessageRecord};
use crate::db::{tool_runs as tool_runs_db, DbResult};
use crate::harness::agent::{ToolRunRecord, TurnOutcome};

/// Distinguishes "field omitted" (`None`, default) from "field present"
/// (`Some(value)`, where `value` may itself be `null`) for PATCH bodies
/// that need to clear a nullable column.
pub fn deserialize_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

/// Builds one SSE event: `name` plus `payload` as its JSON data. Shared
/// by every route that streams a turn (a normal chat message or a
/// recipe) over the same wire format.
pub(crate) fn sse_event(name: &str, payload: Value) -> Event {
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

/// Persists a turn's final assistant message: a normal chat turn's
/// outcome, or a recipe's (recipes build the same `TurnOutcome` shape so
/// this, and everything downstream of it, is shared rather than
/// duplicated).
pub(crate) async fn persist_assistant_message(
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

pub(crate) async fn persist_tool_runs(
    pool: &SqlitePool,
    message_id: &str,
    tool_runs: &[ToolRunRecord],
) {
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

/// Removes this chat's entry from `running_turns` once the turn's (or
/// recipe's) task ends, including on panic.
pub(crate) struct RunningTurnGuard {
    pub chat_id: String,
    pub map: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl Drop for RunningTurnGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.map.lock() {
            guard.remove(&self.chat_id);
        }
    }
}
