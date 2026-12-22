use async_trait::async_trait;
use serde_json::{json, Value};

use super::http_client::{CHAT_TIMEOUT, LIST_TIMEOUT};
use super::sse::SseDecoder;
use super::{
    ChatMessage, ChatRequest, ChatResponse, ChatStream, LlmError, LlmProvider, RemoteModel,
    StreamEvent, ToolCall, Usage,
};

/// Client for any OpenAI-compatible `/v1/chat/completions` + `/v1/models`
/// endpoint (LM Studio, generic OpenAI-compatible servers, and the `/v1`
/// surface Ollama exposes).
pub struct OpenAiCompatProvider {
    client: reqwest::Client,
    /// Used only for the non-streamed `chat` request, which stays silent
    /// until the whole answer is ready and so needs no idle/read timeout
    /// (its own `.timeout(CHAT_TIMEOUT)` is the ceiling instead).
    quiet_client: reqwest::Client,
    base_url: String,
    api_key: Option<String>,
}

impl OpenAiCompatProvider {
    pub fn new(
        client: reqwest::Client,
        quiet_client: reqwest::Client,
        base_url: impl Into<String>,
        api_key: Option<String>,
    ) -> Self {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        Self {
            client,
            quiet_client,
            base_url,
            api_key,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    fn authorize(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.api_key {
            Some(key) if !key.is_empty() => builder.bearer_auth(key),
            _ => builder,
        }
    }

    fn body(request: &ChatRequest, stream: bool) -> Value {
        let messages: Vec<Value> = request.messages.iter().map(message_to_json).collect();

        let mut body = json!({
            "model": request.model,
            "messages": messages,
            "stream": stream,
        });

        if let Some(tools) = &request.tools {
            let tools_json: Vec<Value> = tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.parameters,
                        }
                    })
                })
                .collect();
            body["tools"] = Value::Array(tools_json);
        }
        if let Some(format) = &request.response_format {
            body["response_format"] = format.clone();
        }
        if let Some(temp) = request.temperature {
            body["temperature"] = json!(temp);
        }
        if let Some(max_tokens) = request.max_tokens {
            body["max_tokens"] = json!(max_tokens);
        }
        if stream {
            body["stream_options"] = json!({ "include_usage": true });
        }
        body
    }

    async fn map_error_response(resp: reqwest::Response) -> LlmError {
        let status = resp.status().as_u16();
        let message = resp
            .text()
            .await
            .unwrap_or_else(|e| format!("<failed to read error body: {e}>"));
        LlmError::Api { status, message }
    }
}

fn message_to_json(m: &ChatMessage) -> Value {
    let mut v = json!({
        "role": m.role.to_string(),
        "content": m.content,
    });
    if let Some(id) = &m.tool_call_id {
        v["tool_call_id"] = json!(id);
    }
    if let Some(name) = &m.name {
        v["name"] = json!(name);
    }
    v
}

fn map_request_error(e: reqwest::Error) -> LlmError {
    if e.is_timeout() {
        LlmError::Timeout
    } else {
        LlmError::Http(e.to_string())
    }
}

fn parse_non_stream_response(value: &Value) -> Result<ChatResponse, LlmError> {
    let choice = value
        .get("choices")
        .and_then(|c| c.get(0))
        .ok_or_else(|| LlmError::Parse("missing choices[0]".into()))?;
    let message = choice
        .get("message")
        .ok_or_else(|| LlmError::Parse("missing choices[0].message".into()))?;

    let content = message
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let reasoning = message
        .get("reasoning_content")
        .or_else(|| message.get("reasoning"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let tool_calls = message
        .get("tool_calls")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|tc| {
                    let id = tc.get("id")?.as_str()?.to_string();
                    let function = tc.get("function")?;
                    let name = function.get("name")?.as_str()?.to_string();
                    let arguments = function
                        .get("arguments")
                        .and_then(|a| a.as_str())
                        .unwrap_or("")
                        .to_string();
                    Some(ToolCall {
                        id,
                        name,
                        arguments,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let finish_reason = choice
        .get("finish_reason")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let usage = value.get("usage").map(|u| Usage {
        prompt_tokens: u
            .get("prompt_tokens")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32),
        completion_tokens: u
            .get("completion_tokens")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32),
    });

    Ok(ChatResponse {
        content,
        reasoning,
        tool_calls,
        finish_reason,
        usage,
    })
}

#[async_trait]
impl LlmProvider for OpenAiCompatProvider {
    async fn list_models(&self) -> Result<Vec<RemoteModel>, LlmError> {
        let resp = self
            .authorize(self.client.get(self.url("/models")))
            .timeout(LIST_TIMEOUT)
            .send()
            .await
            .map_err(map_request_error)?;
        if !resp.status().is_success() {
            return Err(Self::map_error_response(resp).await);
        }
        let value: Value = resp
            .json()
            .await
            .map_err(|e| LlmError::Parse(e.to_string()))?;
        let data = value
            .get("data")
            .and_then(|v| v.as_array())
            .ok_or_else(|| LlmError::Parse("missing data[] in models response".into()))?;
        Ok(data
            .iter()
            .filter_map(|m| {
                let id = m.get("id")?.as_str()?.to_string();
                Some(RemoteModel {
                    id,
                    context_len: None,
                })
            })
            .collect())
    }

    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse, LlmError> {
        let body = Self::body(&request, false);
        let resp = self
            .authorize(self.quiet_client.post(self.url("/chat/completions")))
            .json(&body)
            .timeout(CHAT_TIMEOUT)
            .send()
            .await
            .map_err(map_request_error)?;
        if !resp.status().is_success() {
            return Err(Self::map_error_response(resp).await);
        }
        let value: Value = resp
            .json()
            .await
            .map_err(|e| LlmError::Parse(e.to_string()))?;
        parse_non_stream_response(&value)
    }

    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        use futures_util::StreamExt;

        let body = Self::body(&request, true);
        let resp = self
            .authorize(self.client.post(self.url("/chat/completions")))
            .json(&body)
            .send()
            .await
            .map_err(map_request_error)?;
        if !resp.status().is_success() {
            return Err(Self::map_error_response(resp).await);
        }

        let byte_stream = resp.bytes_stream();

        let stream = async_stream::stream! {
            let mut decoder = SseDecoder::new();
            let mut byte_stream = Box::pin(byte_stream);
            let mut finish_reason: Option<String> = None;
            let mut usage: Option<Usage> = None;

            while let Some(chunk) = byte_stream.next().await {
                let chunk = match chunk {
                    Ok(c) => c,
                    Err(e) => {
                        yield Err(map_request_error(e));
                        return;
                    }
                };
                let text = String::from_utf8_lossy(&chunk);
                for payload in decoder.feed(&text) {
                    match parse_stream_payload(&payload, &mut finish_reason, &mut usage) {
                        PayloadOutcome::Done { finish_reason, usage } => {
                            yield Ok(StreamEvent::Done { finish_reason, usage });
                            return;
                        }
                        PayloadOutcome::Events(events) => {
                            for event in events {
                                yield event;
                            }
                        }
                    }
                }
            }
            // The connection ended; flush a final event that never got its
            // trailing blank line instead of silently dropping it.
            if let Some(payload) = decoder.finish() {
                match parse_stream_payload(&payload, &mut finish_reason, &mut usage) {
                    PayloadOutcome::Done { finish_reason, usage } => {
                        yield Ok(StreamEvent::Done { finish_reason, usage });
                        return;
                    }
                    PayloadOutcome::Events(events) => {
                        for event in events {
                            yield event;
                        }
                    }
                }
            }
            yield Ok(StreamEvent::Done { finish_reason, usage });
        };

        Ok(Box::pin(stream))
    }
}

/// Outcome of decoding one SSE data payload from a chat-completion stream.
enum PayloadOutcome {
    Done {
        finish_reason: Option<String>,
        usage: Option<Usage>,
    },
    Events(Vec<Result<StreamEvent, LlmError>>),
}

/// Parses one SSE payload into the `StreamEvent`s it carries, updating the
/// running `finish_reason`/`usage` the caller tracks across the whole
/// stream. Shared between the per-chunk decode loop and the end-of-stream
/// flush so both paths behave identically.
fn parse_stream_payload(
    payload: &str,
    finish_reason: &mut Option<String>,
    usage: &mut Option<Usage>,
) -> PayloadOutcome {
    if payload == "[DONE]" {
        return PayloadOutcome::Done {
            finish_reason: finish_reason.clone(),
            usage: usage.clone(),
        };
    }
    let parsed: Value = match serde_json::from_str(payload) {
        Ok(v) => v,
        Err(e) => return PayloadOutcome::Events(vec![Err(LlmError::Parse(e.to_string()))]),
    };

    let mut events = Vec::new();
    if let Some(u) = parsed.get("usage") {
        *usage = Some(Usage {
            prompt_tokens: u
                .get("prompt_tokens")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32),
            completion_tokens: u
                .get("completion_tokens")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32),
        });
    }
    let Some(choice) = parsed.get("choices").and_then(|c| c.get(0)) else {
        return PayloadOutcome::Events(events);
    };
    if let Some(fr) = choice.get("finish_reason").and_then(|v| v.as_str()) {
        *finish_reason = Some(fr.to_string());
    }
    let Some(delta) = choice.get("delta") else {
        return PayloadOutcome::Events(events);
    };
    if let Some(content) = delta.get("content").and_then(|v| v.as_str()) {
        if !content.is_empty() {
            events.push(Ok(StreamEvent::ContentDelta(content.to_string())));
        }
    }
    if let Some(reasoning) = delta
        .get("reasoning_content")
        .or_else(|| delta.get("reasoning"))
        .and_then(|v| v.as_str())
    {
        if !reasoning.is_empty() {
            events.push(Ok(StreamEvent::ReasoningDelta(reasoning.to_string())));
        }
    }
    if let Some(tool_calls) = delta.get("tool_calls").and_then(|v| v.as_array()) {
        for tc in tool_calls {
            let index = tc.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let id = tc.get("id").and_then(|v| v.as_str()).map(|s| s.to_string());
            let (name, arguments_delta) = match tc.get("function") {
                Some(f) => (
                    f.get("name")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                    f.get("arguments")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                ),
                None => (None, String::new()),
            };
            events.push(Ok(StreamEvent::ToolCallDelta {
                index,
                id,
                name,
                arguments_delta,
            }));
        }
    }
    PayloadOutcome::Events(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{ChatMessage, Role};

    #[test]
    fn builds_request_body_with_optional_fields() {
        let req = ChatRequest {
            model: "qwen".into(),
            messages: vec![ChatMessage::new(Role::User, "hi")],
            tools: None,
            response_format: None,
            temperature: Some(0.2),
            max_tokens: Some(128),
        };
        let body = OpenAiCompatProvider::body(&req, false);
        assert_eq!(body["model"], "qwen");
        assert_eq!(body["stream"], false);
        assert_eq!(body["temperature"].as_f64().unwrap(), 0.2_f32 as f64);
        assert_eq!(body["max_tokens"], 128);
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"], "hi");
    }

    #[test]
    fn parses_non_stream_response_with_reasoning_and_tool_calls() {
        let value = json!({
            "choices": [{
                "message": {
                    "content": "hello",
                    "reasoning_content": "thinking...",
                    "tool_calls": [{
                        "id": "call_1",
                        "function": { "name": "search", "arguments": "{\"q\":\"x\"}" }
                    }]
                },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        });
        let parsed = parse_non_stream_response(&value).unwrap();
        assert_eq!(parsed.content, "hello");
        assert_eq!(parsed.reasoning.as_deref(), Some("thinking..."));
        assert_eq!(parsed.tool_calls.len(), 1);
        assert_eq!(parsed.tool_calls[0].name, "search");
        assert_eq!(parsed.finish_reason.as_deref(), Some("stop"));
        assert_eq!(parsed.usage.unwrap().prompt_tokens, Some(10));
    }
}
