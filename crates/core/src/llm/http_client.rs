use std::time::Duration;

/// Per-request timeout for a chat completion call (streaming excluded: it
/// has no total timeout, only the client's idle/read timeout applies).
/// Generous on purpose: a local model that reasons before a long
/// structured answer easily needs several minutes for one request.
pub const CHAT_TIMEOUT: Duration = Duration::from_secs(600);

/// Per-request timeout for cheap listing calls (`/models`, Ollama
/// `/api/tags` and `/api/show`).
pub const LIST_TIMEOUT: Duration = Duration::from_secs(15);

/// Timeouts baked into the shared client itself. `connect` bounds how long
/// establishing the TCP/TLS connection may take; `idle` bounds how long the
/// client waits between reads once a response is streaming, so a slow but
/// steady token stream is never killed just for running long. Callers that
/// want a hard ceiling on a single request add a `.timeout(...)` on that
/// request instead (see `CHAT_TIMEOUT` / `LIST_TIMEOUT`).
#[derive(Debug, Clone, Copy)]
pub struct HttpTimeouts {
    pub connect: Duration,
    pub idle: Duration,
}

impl Default for HttpTimeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            // A stalled *streamed* response must not take minutes to give
            // up on; non-streamed chat, which sends nothing until it is
            // complete, uses the separate quiet client instead (see
            // `build_quiet_client`).
            idle: Duration::from_secs(120),
        }
    }
}

/// Builds the reqwest client shared by every provider implementation.
/// Carries a non-identifying user agent and the connect/idle timeouts
/// above; it intentionally has no total request timeout so streaming
/// responses are not cut off.
pub fn build_client(timeouts: HttpTimeouts) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(timeouts.connect)
        .read_timeout(timeouts.idle)
        .user_agent(user_agent())
        .build()
        .expect("http client builder is infallible with these options")
}

/// Builds a client for requests that may stay silent for a long time on
/// purpose, such as a non-streamed chat completion (nothing arrives until
/// the whole answer is ready). Same connect timeout and user agent as
/// `build_client`, but no `read_timeout`: the caller's own `.timeout(...)`
/// on the request (e.g. `CHAT_TIMEOUT`) is the only ceiling.
pub fn build_quiet_client(timeouts: HttpTimeouts) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(timeouts.connect)
        .user_agent(user_agent())
        .build()
        .expect("http client builder is infallible with these options")
}

pub fn user_agent() -> String {
    format!("tekmeris/{}", env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agent_carries_no_personal_data() {
        let ua = user_agent();
        assert!(ua.starts_with("tekmeris/"));
    }

    #[test]
    fn idle_limit_is_short_so_a_stalled_stream_fails_fast() {
        let t = HttpTimeouts::default();
        assert_eq!(t.connect, Duration::from_secs(10));
        assert_eq!(t.idle, Duration::from_secs(120));
    }
}
