use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;

use super::{
    ChatRequest, ChatResponse, ChatStream, LlmError, LlmProvider, RemoteModel, StreamEvent,
};

/// Scripted [`LlmProvider`] for tests. Responses and stream events are
/// queued up front and consumed FIFO; every received request is recorded so
/// tests can assert on what was sent to the "provider".
#[derive(Default)]
pub struct MockProvider {
    state: Mutex<State>,
}

#[derive(Default)]
struct ScriptedStream {
    events: Vec<Result<StreamEvent, LlmError>>,
    /// Delay before yielding each event, used to make tests that race the
    /// stream against something else (e.g. a client disconnect) deterministic.
    delay: Option<Duration>,
}

#[derive(Default)]
struct State {
    models: Vec<RemoteModel>,
    responses: VecDeque<Result<ChatResponse, LlmError>>,
    streams: VecDeque<ScriptedStream>,
    received_chat: Vec<ChatRequest>,
    received_stream: Vec<ChatRequest>,
    /// When set, the next `chat_stream` call panics instead of returning
    /// a stream, so tests can exercise panic handling in the agent loop.
    panic_next_stream: bool,
}

impl MockProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_models(&self, models: Vec<RemoteModel>) {
        self.state.lock().unwrap().models = models;
    }

    pub fn push_response(&self, response: ChatResponse) {
        self.state.lock().unwrap().responses.push_back(Ok(response));
    }

    pub fn push_response_error(&self, error: LlmError) {
        self.state.lock().unwrap().responses.push_back(Err(error));
    }

    /// Queues a scripted stream. Each item is yielded in order; an `Err`
    /// item simulates the provider failing mid-stream.
    pub fn push_stream(&self, events: Vec<Result<StreamEvent, LlmError>>) {
        self.push_stream_delayed(events, None);
    }

    /// Like [`push_stream`](Self::push_stream), but waits `delay` before
    /// yielding each event instead of handing the whole script back at
    /// once. Useful for tests that need the stream to still be "in
    /// flight" after some other action (e.g. reading the first SSE event).
    pub fn push_stream_delayed(
        &self,
        events: Vec<Result<StreamEvent, LlmError>>,
        delay: Option<Duration>,
    ) {
        self.state
            .lock()
            .unwrap()
            .streams
            .push_back(ScriptedStream { events, delay });
    }

    /// Makes the next `chat_stream` call panic instead of returning a
    /// stream, for tests that exercise the caller's panic handling.
    pub fn push_panic_stream(&self) {
        self.state.lock().unwrap().panic_next_stream = true;
    }

    pub fn received_chat_requests(&self) -> Vec<ChatRequest> {
        self.state.lock().unwrap().received_chat.clone()
    }

    pub fn received_stream_requests(&self) -> Vec<ChatRequest> {
        self.state.lock().unwrap().received_stream.clone()
    }
}

#[async_trait]
impl LlmProvider for MockProvider {
    async fn list_models(&self) -> Result<Vec<RemoteModel>, LlmError> {
        Ok(self.state.lock().unwrap().models.clone())
    }

    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse, LlmError> {
        let mut guard = self.state.lock().unwrap();
        guard.received_chat.push(request);
        guard
            .responses
            .pop_front()
            .unwrap_or_else(|| Ok(ChatResponse::default()))
    }

    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        let scripted = {
            let mut guard = self.state.lock().unwrap();
            if guard.panic_next_stream {
                guard.panic_next_stream = false;
                drop(guard);
                panic!("MockProvider: scripted panic in chat_stream");
            }
            guard.received_stream.push(request);
            guard.streams.pop_front().unwrap_or_default()
        };
        match scripted.delay {
            Some(delay) => {
                let stream = async_stream::stream! {
                    for event in scripted.events {
                        tokio::time::sleep(delay).await;
                        yield event;
                    }
                };
                Ok(Box::pin(stream))
            }
            None => Ok(Box::pin(futures::stream::iter(scripted.events))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    #[tokio::test]
    async fn records_requests_and_replays_scripted_response() {
        let mock = MockProvider::new();
        mock.push_response(ChatResponse {
            content: "hi there".into(),
            ..Default::default()
        });
        let resp = mock
            .chat(ChatRequest {
                model: "m".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(resp.content, "hi there");
        assert_eq!(mock.received_chat_requests().len(), 1);
    }

    #[tokio::test]
    async fn replays_scripted_stream_events_in_order() {
        let mock = MockProvider::new();
        mock.push_stream(vec![
            Ok(StreamEvent::ContentDelta("he".into())),
            Ok(StreamEvent::ContentDelta("llo".into())),
            Ok(StreamEvent::Done {
                finish_reason: Some("stop".into()),
                usage: None,
            }),
        ]);
        let mut stream = mock
            .chat_stream(ChatRequest {
                model: "m".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let mut out = Vec::new();
        while let Some(ev) = stream.next().await {
            out.push(ev.unwrap());
        }
        assert_eq!(out.len(), 3);
    }
}
