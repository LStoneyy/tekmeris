use async_trait::async_trait;
use serde_json::Value;

use super::http_client::LIST_TIMEOUT;
use super::openai_compat::OpenAiCompatProvider;
use super::{ChatRequest, ChatResponse, ChatStream, LlmError, LlmProvider, RemoteModel};

/// Talks to Ollama: chat goes through its OpenAI-compatible `/v1` surface,
/// while model listing and context-length lookup use the native API because
/// `/v1/models` on Ollama does not expose context length.
pub struct OllamaProvider {
    client: reqwest::Client,
    /// Base URL without a trailing `/v1`, e.g. `http://host:11434`.
    native_base: String,
    compat: OpenAiCompatProvider,
}

impl OllamaProvider {
    pub fn new(
        client: reqwest::Client,
        quiet_client: reqwest::Client,
        base_url: impl Into<String>,
    ) -> Self {
        let raw = base_url.into();
        let trimmed = raw.trim_end_matches('/');
        let native_base = trimmed.strip_suffix("/v1").unwrap_or(trimmed).to_string();
        let v1_base = format!("{native_base}/v1");
        let compat = OpenAiCompatProvider::new(client.clone(), quiet_client, v1_base, None);
        Self {
            client,
            native_base,
            compat,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.native_base, path)
    }

    async fn context_len_for(&self, model: &str) -> Option<u32> {
        let resp = self
            .client
            .post(self.url("/api/show"))
            .json(&serde_json::json!({ "name": model, "model": model }))
            .timeout(LIST_TIMEOUT)
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let value: Value = resp.json().await.ok()?;
        find_context_length(&value)
    }
}

/// Ollama's `/api/show` nests context length under `model_info` with
/// architecture-specific keys like `llama.context_length`.
fn find_context_length(value: &Value) -> Option<u32> {
    let info = value.get("model_info")?.as_object()?;
    for (key, v) in info {
        if key.ends_with("context_length") {
            if let Some(n) = v.as_u64() {
                return Some(n as u32);
            }
        }
    }
    None
}

#[async_trait]
impl LlmProvider for OllamaProvider {
    async fn list_models(&self) -> Result<Vec<RemoteModel>, LlmError> {
        let resp = self
            .client
            .get(self.url("/api/tags"))
            .timeout(LIST_TIMEOUT)
            .send()
            .await
            .map_err(|e| LlmError::Http(e.to_string()))?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let message = resp.text().await.unwrap_or_default();
            return Err(LlmError::Api { status, message });
        }
        let value: Value = resp
            .json()
            .await
            .map_err(|e| LlmError::Parse(e.to_string()))?;
        let models = value
            .get("models")
            .and_then(|v| v.as_array())
            .ok_or_else(|| LlmError::Parse("missing models[] in /api/tags response".into()))?;

        let mut out = Vec::new();
        for m in models {
            let Some(name) = m.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let context_len = self.context_len_for(name).await;
            out.push(RemoteModel {
                id: name.to_string(),
                context_len,
            });
        }
        Ok(out)
    }

    async fn chat(&self, request: ChatRequest) -> Result<ChatResponse, LlmError> {
        self.compat.chat(request).await
    }

    async fn chat_stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        self.compat.chat_stream(request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_base_url_with_v1_suffix() {
        let timeouts = crate::llm::http_client::HttpTimeouts::default();
        let client = crate::llm::http_client::build_client(timeouts);
        let quiet_client = crate::llm::http_client::build_quiet_client(timeouts);
        let p = OllamaProvider::new(client, quiet_client, "http://host:11434/v1/");
        assert_eq!(p.native_base, "http://host:11434");
    }

    #[test]
    fn normalizes_base_url_without_v1_suffix() {
        let timeouts = crate::llm::http_client::HttpTimeouts::default();
        let client = crate::llm::http_client::build_client(timeouts);
        let quiet_client = crate::llm::http_client::build_quiet_client(timeouts);
        let p = OllamaProvider::new(client, quiet_client, "http://host:11434");
        assert_eq!(p.native_base, "http://host:11434");
    }

    #[test]
    fn finds_context_length_by_suffix_key() {
        let value = serde_json::json!({ "model_info": { "qwen3.context_length": 32768 } });
        assert_eq!(find_context_length(&value), Some(32768));
    }

    #[test]
    fn missing_context_length_is_none() {
        let value = serde_json::json!({ "model_info": {} });
        assert_eq!(find_context_length(&value), None);
    }
}
