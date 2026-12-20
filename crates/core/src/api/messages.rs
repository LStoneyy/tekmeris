use std::convert::Infallible;

use axum::extract::{Path, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::messages::{self, MessageRecord};
use crate::db::{chats, models, new_id, projects, providers};
use crate::error::{ApiError, ApiResult};
use crate::llm::{ChatMessage, ChatRequest, Role, StreamEvent};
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

fn to_chat_message(record: &MessageRecord) -> ChatMessage {
    ChatMessage::new(role_from_str(&record.role), record.content.clone())
}

#[derive(Default)]
struct ToolCallAccum {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
}

fn accumulate_tool_call(
    accum: &mut Vec<ToolCallAccum>,
    index: usize,
    id: Option<String>,
    name: Option<String>,
    arguments_delta: String,
) {
    while accum.len() <= index {
        accum.push(ToolCallAccum::default());
    }
    let entry = &mut accum[index];
    if id.is_some() {
        entry.id = id;
    }
    if name.is_some() {
        entry.name = name;
    }
    entry.arguments.push_str(&arguments_delta);
}

fn tool_calls_to_json(accum: &[ToolCallAccum]) -> Option<Value> {
    if accum.is_empty() {
        return None;
    }
    let arr: Vec<Value> = accum
        .iter()
        .map(|t| {
            json!({
                "id": t.id.clone().unwrap_or_default(),
                "name": t.name.clone().unwrap_or_default(),
                "arguments": t.arguments,
            })
        })
        .collect();
    Some(Value::Array(arr))
}

fn sse_event(name: &str, payload: Value) -> Event {
    Event::default().event(name).json_data(payload).unwrap()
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

    let mut chat_messages: Vec<ChatMessage> = history.iter().map(to_chat_message).collect();
    chat_messages.push(ChatMessage::new(Role::User, body.content.clone()));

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

    // The provider is consumed and the assistant message persisted in a
    // detached task, not in the SSE generator below: if the client drops
    // the response (closes the tab, navigates away, ...) the generator
    // stops being polled, but this task keeps running to completion and
    // still saves whatever the model produced. The generator only forwards
    // whatever comes out of the channel; sending on it never blocks the
    // task on a gone receiver since `send` fails immediately once dropped.
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Event>(32);

    tokio::spawn(async move {
        let _ = tx
            .send(sse_event(
                "message_start",
                json!({
                    "user_message": user_message_response,
                    "assistant_message_id": assistant_message_id,
                }),
            ))
            .await;

        let request = ChatRequest {
            model: model_name,
            messages: chat_messages,
            ..Default::default()
        };

        let mut content = String::new();
        let mut reasoning = String::new();
        let mut tool_calls: Vec<ToolCallAccum> = Vec::new();

        match provider.chat_stream(request).await {
            Ok(mut inner) => {
                let mut stream_error = None;
                while let Some(event) = inner.next().await {
                    match event {
                        Ok(StreamEvent::ContentDelta(text)) => {
                            content.push_str(&text);
                            let _ = tx.send(sse_event("delta", json!({ "text": text }))).await;
                        }
                        Ok(StreamEvent::ReasoningDelta(text)) => {
                            reasoning.push_str(&text);
                            let _ = tx
                                .send(sse_event("reasoning", json!({ "text": text })))
                                .await;
                        }
                        Ok(StreamEvent::ToolCallDelta {
                            index,
                            id,
                            name,
                            arguments_delta,
                        }) => {
                            accumulate_tool_call(&mut tool_calls, index, id, name, arguments_delta);
                        }
                        Ok(StreamEvent::Done { .. }) => {}
                        Err(e) => {
                            stream_error = Some(e);
                            break;
                        }
                    }
                }

                let tool_calls_value = tool_calls_to_json(&tool_calls);
                let persisted = messages::create(
                    &pool,
                    &chat_id,
                    "assistant",
                    &content,
                    if reasoning.is_empty() {
                        None
                    } else {
                        Some(reasoning.as_str())
                    },
                    tool_calls_value.as_ref(),
                    None,
                    Some(&model_id_owned),
                )
                .await;

                match (persisted, stream_error) {
                    (Ok(message), None) => {
                        let _ = tx
                            .send(sse_event(
                                "done",
                                json!({ "message": MessageResponse::from(message) }),
                            ))
                            .await;
                    }
                    (Ok(_), Some(e)) => {
                        let _ = tx
                            .send(sse_event(
                                "error",
                                json!({ "code": "provider_error", "message": e.to_string() }),
                            ))
                            .await;
                    }
                    (Err(db_err), _) => {
                        let _ = tx
                            .send(sse_event(
                                "error",
                                json!({ "code": "internal_error", "message": db_err.to_string() }),
                            ))
                            .await;
                    }
                }
            }
            Err(e) => {
                let _ = tx
                    .send(sse_event(
                        "error",
                        json!({ "code": "provider_error", "message": e.to_string() }),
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
}
