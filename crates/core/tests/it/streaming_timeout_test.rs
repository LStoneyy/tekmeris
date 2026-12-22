//! `chat_stream` must survive a slow-but-steady response (no total timeout)
//! and still time out an actually stalled one (the idle/read timeout).
//! Exercised against a tiny hand-rolled HTTP/1.1 server so the exact
//! timing between chunks is under the test's control.

use std::time::Duration;

use futures_util::StreamExt;
use tekmeris_core::llm::http_client::{build_client, build_quiet_client, HttpTimeouts};
use tekmeris_core::llm::{
    ChatMessage, ChatRequest, LlmError, LlmProvider, OpenAiCompatProvider, Role,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn chat_request() -> ChatRequest {
    ChatRequest {
        model: "qwen".into(),
        messages: vec![ChatMessage::new(Role::User, "hi")],
        ..Default::default()
    }
}

/// Starts a one-shot HTTP/1.1 server that replies to any request with a
/// chunked `text/event-stream` body: one SSE `data:` event per entry in
/// `events`, waiting the given delay before sending each one. If
/// `send_final_chunk` is false the stream never sends the terminating
/// `0\r\n\r\n` chunk and never closes, simulating a connection that goes
/// idle instead of ending.
async fn spawn_sse_server(events: Vec<(Duration, String)>, send_final_chunk: bool) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        // Drain whatever the client sent; we don't need to parse it.
        let mut buf = [0u8; 8192];
        let _ = tokio::time::timeout(Duration::from_millis(500), socket.read(&mut buf)).await;

        let header = "HTTP/1.1 200 OK\r\n\
             Content-Type: text/event-stream\r\n\
             Transfer-Encoding: chunked\r\n\
             Connection: close\r\n\r\n";
        if socket.write_all(header.as_bytes()).await.is_err() {
            return;
        }

        for (delay, payload) in events {
            tokio::time::sleep(delay).await;
            let body = format!("data: {payload}\n\n");
            let framed = format!("{:x}\r\n{}\r\n", body.len(), body);
            if socket.write_all(framed.as_bytes()).await.is_err() {
                return;
            }
            if socket.flush().await.is_err() {
                return;
            }
        }

        if send_final_chunk {
            let _ = socket.write_all(b"0\r\n\r\n").await;
        } else {
            // Hold the connection open without sending anything further;
            // the client's idle/read timeout must be the thing that ends
            // the request, not a dropped connection.
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });

    format!("http://{addr}")
}

#[tokio::test]
async fn slow_but_steady_stream_completes_without_a_total_timeout() {
    // Every gap between chunks is well under the idle timeout, but the
    // stream's total duration is not: with the old single `.timeout(...)`
    // client-wide setting this would have been killed partway through.
    let timeouts = HttpTimeouts {
        connect: Duration::from_millis(500),
        idle: Duration::from_millis(300),
    };
    let events = vec![
        (
            Duration::from_millis(60),
            "{\"choices\":[{\"delta\":{\"content\":\"a\"}}]}".to_string(),
        ),
        (
            Duration::from_millis(60),
            "{\"choices\":[{\"delta\":{\"content\":\"b\"}}]}".to_string(),
        ),
        (
            Duration::from_millis(60),
            "{\"choices\":[{\"delta\":{\"content\":\"c\"}}]}".to_string(),
        ),
        (
            Duration::from_millis(60),
            "{\"choices\":[{\"delta\":{\"content\":\"d\"}}]}".to_string(),
        ),
        (Duration::from_millis(60), "[DONE]".to_string()),
    ];
    // total ~300ms across 5 hops, each hop well under the 300ms idle
    // timeout on its own.
    let base_url = spawn_sse_server(events, true).await;

    let provider = OpenAiCompatProvider::new(
        build_client(timeouts),
        build_quiet_client(timeouts),
        base_url,
        None,
    );
    let mut stream = provider.chat_stream(chat_request()).await.unwrap();

    let mut content = String::new();
    while let Some(event) = stream.next().await {
        match event.unwrap() {
            tekmeris_core::llm::StreamEvent::ContentDelta(text) => content.push_str(&text),
            tekmeris_core::llm::StreamEvent::Done { .. } => {}
            other => panic!("unexpected event: {other:?}"),
        }
    }

    assert_eq!(content, "abcd");
}

#[tokio::test]
async fn idle_stream_exceeding_the_idle_timeout_yields_a_timeout_error() {
    let timeouts = HttpTimeouts {
        connect: Duration::from_millis(500),
        idle: Duration::from_millis(150),
    };
    // One event arrives promptly, then the server goes silent for far
    // longer than the 150ms idle timeout without closing the connection.
    let events = vec![(
        Duration::from_millis(10),
        "{\"choices\":[{\"delta\":{\"content\":\"a\"}}]}".to_string(),
    )];
    let base_url = spawn_sse_server(events, false).await;

    let provider = OpenAiCompatProvider::new(
        build_client(timeouts),
        build_quiet_client(timeouts),
        base_url,
        None,
    );
    let mut stream = provider.chat_stream(chat_request()).await.unwrap();

    let mut saw_timeout = false;
    while let Some(event) = stream.next().await {
        match event {
            Ok(_) => continue,
            Err(LlmError::Timeout) => {
                saw_timeout = true;
                break;
            }
            Err(other) => panic!("expected a timeout error, got {other:?}"),
        }
    }

    assert!(saw_timeout, "expected the idle stream to time out");
}
