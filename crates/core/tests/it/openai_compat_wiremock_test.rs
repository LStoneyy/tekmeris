use futures_util::StreamExt;
use serde_json::json;
use tekmeris_core::llm::http_client::{build_client, HttpTimeouts};
use tekmeris_core::llm::probe::probe_model;
use tekmeris_core::llm::{
    ChatMessage, ChatRequest, LlmError, LlmProvider, OpenAiCompatProvider, Role, StreamEvent,
};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn provider(base_url: String) -> OpenAiCompatProvider {
    OpenAiCompatProvider::new(build_client(HttpTimeouts::default()), base_url, None)
}

fn chat_request() -> ChatRequest {
    ChatRequest {
        model: "qwen".into(),
        messages: vec![ChatMessage::new(Role::User, "hi")],
        ..Default::default()
    }
}

#[tokio::test]
async fn non_stream_chat_parses_content_and_usage() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "message": { "content": "hello there" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 3, "completion_tokens": 2 }
        })))
        .mount(&server)
        .await;

    let p = provider(server.uri());
    let resp = p.chat(chat_request()).await.unwrap();
    assert_eq!(resp.content, "hello there");
    assert_eq!(resp.finish_reason.as_deref(), Some("stop"));
    assert_eq!(resp.usage.unwrap().prompt_tokens, Some(3));
}

#[tokio::test]
async fn http_error_status_is_mapped_to_api_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(500).set_body_string("internal failure"))
        .mount(&server)
        .await;

    let p = provider(server.uri());
    let err = p.chat(chat_request()).await.unwrap_err();
    match err {
        LlmError::Api { status, message } => {
            assert_eq!(status, 500);
            assert!(message.contains("internal failure"));
        }
        other => panic!("expected Api error, got {other:?}"),
    }
}

#[tokio::test]
async fn streaming_chat_yields_reasoning_content_and_tool_call_deltas() {
    let server = MockServer::start().await;
    let sse_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"thinking\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"He\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"llo\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"search\",\"arguments\":\"{\\\"q\\\":1}\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
        "data: [DONE]\n\n",
    );
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_body),
        )
        .mount(&server)
        .await;

    let p = provider(server.uri());
    let mut stream = p.chat_stream(chat_request()).await.unwrap();
    let mut events = Vec::new();
    while let Some(ev) = stream.next().await {
        events.push(ev.unwrap());
    }

    assert_eq!(events[0], StreamEvent::ReasoningDelta("thinking".into()));
    assert_eq!(events[1], StreamEvent::ContentDelta("He".into()));
    assert_eq!(events[2], StreamEvent::ContentDelta("llo".into()));
    match &events[3] {
        StreamEvent::ToolCallDelta {
            id,
            name,
            arguments_delta,
            ..
        } => {
            assert_eq!(id.as_deref(), Some("call_1"));
            assert_eq!(name.as_deref(), Some("search"));
            assert_eq!(arguments_delta, "{\"q\":1}");
        }
        other => panic!("expected ToolCallDelta, got {other:?}"),
    }
    match events.last().unwrap() {
        StreamEvent::Done {
            finish_reason,
            usage,
        } => {
            assert_eq!(finish_reason.as_deref(), Some("stop"));
            assert_eq!(usage.as_ref().unwrap().prompt_tokens, Some(1));
        }
        other => panic!("expected Done, got {other:?}"),
    }
}

#[tokio::test]
async fn probe_runs_against_a_real_openai_compat_provider() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "message": { "content": "Berlin" },
                "finish_reason": "stop"
            }]
        })))
        .mount(&server)
        .await;

    let p = provider(server.uri());
    let caps = probe_model(&p, "qwen", Some(8192)).await;
    assert!(caps.german_probe_ok);
    assert_eq!(caps.context_len, Some(8192));
}
