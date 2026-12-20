use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{ChatMessage, ChatRequest, LlmProvider, Role, ToolDef};

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Capability profile of a model, stored as `models.capabilities` JSON.
/// Every check is independent; a failing one does not abort the others.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ModelCapabilities {
    pub streaming: bool,
    pub tool_calling: bool,
    pub json_schema: bool,
    pub context_len: Option<u32>,
    pub german_probe_ok: bool,
}

pub async fn probe_model(
    provider: &dyn LlmProvider,
    model: &str,
    context_len_hint: Option<u32>,
) -> ModelCapabilities {
    let streaming = with_timeout(check_streaming(provider, model)).await;
    let tool_calling = with_timeout(check_tool_calling(provider, model)).await;
    let json_schema = with_timeout(check_json_schema(provider, model)).await;
    let german_probe_ok = with_timeout(check_german_probe(provider, model)).await;

    ModelCapabilities {
        streaming,
        tool_calling,
        json_schema,
        context_len: context_len_hint,
        german_probe_ok,
    }
}

async fn with_timeout(fut: impl std::future::Future<Output = bool>) -> bool {
    tokio::time::timeout(PROBE_TIMEOUT, fut)
        .await
        .unwrap_or(false)
}

async fn check_streaming(provider: &dyn LlmProvider, model: &str) -> bool {
    let request = ChatRequest {
        model: model.to_string(),
        messages: vec![ChatMessage::new(Role::User, "Say hello in one short word.")],
        ..Default::default()
    };
    let Ok(mut stream) = provider.chat_stream(request).await else {
        return false;
    };
    let mut saw_any = false;
    while let Some(event) = stream.next().await {
        if event.is_ok() {
            saw_any = true;
        }
    }
    saw_any
}

async fn check_tool_calling(provider: &dyn LlmProvider, model: &str) -> bool {
    let tool = ToolDef {
        name: "get_weather".to_string(),
        description: "Returns the weather for a city.".to_string(),
        parameters: json!({
            "type": "object",
            "properties": { "city": { "type": "string" } },
            "required": ["city"]
        }),
    };
    let request = ChatRequest {
        model: model.to_string(),
        messages: vec![ChatMessage::new(
            Role::User,
            "Call the get_weather tool for the city Berlin.",
        )],
        tools: Some(vec![tool]),
        ..Default::default()
    };
    match provider.chat(request).await {
        Ok(resp) => !resp.tool_calls.is_empty(),
        Err(_) => false,
    }
}

async fn check_json_schema(provider: &dyn LlmProvider, model: &str) -> bool {
    let schema = json!({
        "type": "json_schema",
        "json_schema": {
            "name": "probe",
            "schema": {
                "type": "object",
                "properties": { "ok": { "type": "boolean" } },
                "required": ["ok"]
            }
        }
    });
    let request = ChatRequest {
        model: model.to_string(),
        messages: vec![ChatMessage::new(
            Role::User,
            "Reply with JSON {\"ok\": true} and nothing else.",
        )],
        response_format: Some(schema),
        ..Default::default()
    };
    match provider.chat(request).await {
        Ok(resp) => serde_json::from_str::<serde_json::Value>(&resp.content).is_ok(),
        Err(_) => false,
    }
}

async fn check_german_probe(provider: &dyn LlmProvider, model: &str) -> bool {
    let request = ChatRequest {
        model: model.to_string(),
        messages: vec![ChatMessage::new(
            Role::User,
            "Was ist die Hauptstadt von Deutschland? Antworte in einem Wort.",
        )],
        ..Default::default()
    };
    match provider.chat(request).await {
        Ok(resp) => !resp.content.trim().is_empty(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{ChatResponse, MockProvider, StreamEvent, ToolCall};

    #[tokio::test]
    async fn probe_reports_each_capability_independently() {
        let mock = MockProvider::new();
        // streaming check
        mock.push_stream(vec![Ok(StreamEvent::ContentDelta("hallo".into()))]);
        // tool calling check
        mock.push_response(ChatResponse {
            tool_calls: vec![ToolCall {
                id: "1".into(),
                name: "get_weather".into(),
                arguments: "{}".into(),
            }],
            ..Default::default()
        });
        // json schema check
        mock.push_response(ChatResponse {
            content: "{\"ok\": true}".into(),
            ..Default::default()
        });
        // german probe check
        mock.push_response(ChatResponse {
            content: "Berlin".into(),
            ..Default::default()
        });

        let caps = probe_model(&mock, "model-1", Some(32768)).await;
        assert!(caps.streaming);
        assert!(caps.tool_calling);
        assert!(caps.json_schema);
        assert!(caps.german_probe_ok);
        assert_eq!(caps.context_len, Some(32768));
    }

    #[tokio::test]
    async fn one_failing_check_does_not_abort_the_others() {
        let mock = MockProvider::new();
        mock.push_stream(vec![]); // streaming: no events -> false
        mock.push_response_error(crate::llm::LlmError::Other("boom".into())); // tool calling fails
        mock.push_response(ChatResponse {
            content: "not json".into(),
            ..Default::default()
        }); // json schema fails
        mock.push_response(ChatResponse {
            content: "Berlin".into(),
            ..Default::default()
        });

        let caps = probe_model(&mock, "model-1", None).await;
        assert!(!caps.streaming);
        assert!(!caps.tool_calling);
        assert!(!caps.json_schema);
        assert!(caps.german_probe_ok);
        assert_eq!(caps.context_len, None);
    }
}
