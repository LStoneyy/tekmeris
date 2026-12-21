//! Embeds text via an external OpenAI-compatible `/embeddings` endpoint
//! instead of a model loaded inside this process. Entirely settings-driven
//! (see [`load_config`]) so it can point at LM Studio, vLLM, a hosted API,
//! or anything else that speaks the same request/response shape.

use std::sync::RwLock;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;
use sqlx::SqlitePool;

use super::embed::Embedder;
use crate::db;

/// Per-request timeout. A constant rather than something read from
/// settings - the point is to bound one call, not to be tuned per
/// request. Shortened in tests via [`RemoteEmbedder::with_timeout`] so a
/// deliberately unreachable mock server doesn't make a test wait out the
/// real value.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// At most this many texts go into one `/embeddings` request; a larger
/// batch is split and the results are reassembled in the original order.
const MAX_BATCH: usize = 32;

/// Hard cap on how much of an `/embeddings` response is ever buffered.
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// Short, fixed text embedded once to learn the server's vector
/// dimension. Carries no information about any user.
const PROBE_TEXT: &str = "tekmeris embedding probe";

const SETTINGS_MODE: &str = "embedding.mode";
const SETTINGS_BASE_URL: &str = "embedding.base_url";
const SETTINGS_MODEL: &str = "embedding.model";
const SETTINGS_API_KEY: &str = "embedding.api_key";

/// Resolved settings for one request: where to send it, with what
/// credential, for which model. Never stored on [`RemoteEmbedder`] itself
/// (re-read from `settings` on every `prepare()`), so a `Debug` of the
/// embedder can never print an API key.
struct RemoteConfig {
    base_url: String,
    api_key: Option<String>,
    model: String,
}

fn non_empty(v: Option<&serde_json::Value>) -> Option<String> {
    v.and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Reads the embedding configuration straight from `settings`. When no
/// base URL is configured for embedding specifically, falls back to the
/// base URL/key of the oldest configured LLM provider - there is no
/// "default provider" concept in the schema, so the oldest (first
/// created) stands in for it. Pure DB reads, no network call, so
/// [`mode_and_configured`] (used by the status route) can call this too.
async fn load_config(pool: &SqlitePool) -> anyhow::Result<Option<RemoteConfig>> {
    let settings = db::settings::get_all(pool).await?;
    let mode = settings
        .get(SETTINGS_MODE)
        .and_then(|v| v.as_str())
        .unwrap_or("remote");
    if mode == "off" {
        return Ok(None);
    }
    let Some(model) = non_empty(settings.get(SETTINGS_MODEL)) else {
        return Ok(None);
    };
    let mut base_url = non_empty(settings.get(SETTINGS_BASE_URL));
    let mut api_key = non_empty(settings.get(SETTINGS_API_KEY));
    if base_url.is_none() {
        if let Some(provider) = db::providers::list(pool).await?.into_iter().next() {
            base_url = Some(provider.base_url);
            if api_key.is_none() {
                api_key = provider.api_key;
            }
        }
    }
    let Some(base_url) = base_url else {
        return Ok(None);
    };
    Ok(Some(RemoteConfig {
        base_url: base_url.trim_end_matches('/').to_string(),
        api_key,
        model,
    }))
}

/// Settings-only snapshot for `GET /retrieval/status`: the configured
/// mode and whether embedding has enough settings to be attempted.
/// Deliberately makes no network call.
pub async fn mode_and_configured(pool: &SqlitePool) -> anyhow::Result<(String, bool)> {
    let settings = db::settings::get_all(pool).await?;
    let mode = settings
        .get(SETTINGS_MODE)
        .and_then(|v| v.as_str())
        .unwrap_or("remote")
        .to_string();
    let configured = match mode.as_str() {
        "off" => false,
        "local" => non_empty(settings.get(SETTINGS_MODEL)).is_some(),
        _ => load_config(pool).await?.is_some(),
    };
    Ok((mode, configured))
}

#[derive(Debug, Clone)]
struct Cached {
    base_url: String,
    model: String,
    dim: usize,
}

/// Turns text into vectors via a remote `/embeddings` endpoint.
pub struct RemoteEmbedder {
    pool: SqlitePool,
    client: reqwest::Client,
    request_timeout: Duration,
    cached: RwLock<Option<Cached>>,
}

impl std::fmt::Debug for RemoteEmbedder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let cached = self.cached.read().unwrap_or_else(|e| e.into_inner());
        f.debug_struct("RemoteEmbedder")
            .field("cached", &*cached)
            .finish()
    }
}

impl RemoteEmbedder {
    pub fn new(pool: SqlitePool, client: reqwest::Client) -> Self {
        Self::with_timeout(pool, client, REQUEST_TIMEOUT)
    }

    /// Like [`new`](Self::new), but with a custom per-request timeout.
    /// Exposed so tests can shorten it instead of waiting out the real
    /// constant against a deliberately unreachable mock server.
    pub fn with_timeout(
        pool: SqlitePool,
        client: reqwest::Client,
        request_timeout: Duration,
    ) -> Self {
        Self {
            pool,
            client,
            request_timeout,
            cached: RwLock::new(None),
        }
    }

    /// Re-reads settings and, if the resolved base URL/model differ from
    /// what the dimension was last learned for, probes the server with a
    /// single short text. Returns `Ok(None)` when not configured.
    async fn ensure_ready(&self) -> anyhow::Result<Option<RemoteConfig>> {
        let Some(cfg) = load_config(&self.pool).await? else {
            return Ok(None);
        };
        let needs_probe = {
            let cached = self.cached.read().unwrap();
            !matches!(cached.as_ref(), Some(c) if c.base_url == cfg.base_url && c.model == cfg.model)
        };
        if needs_probe {
            let vectors = self
                .request_batch(&cfg, &[PROBE_TEXT.to_string()], None)
                .await?;
            let dim = vectors
                .into_iter()
                .next()
                .ok_or_else(|| anyhow::anyhow!("probe response carried no vector"))?
                .len();
            *self.cached.write().unwrap() = Some(Cached {
                base_url: cfg.base_url.clone(),
                model: cfg.model.clone(),
                dim,
            });
        }
        Ok(Some(cfg))
    }

    fn cached_dim(&self) -> usize {
        self.cached
            .read()
            .unwrap()
            .as_ref()
            .map(|c| c.dim)
            .unwrap_or(0)
    }

    async fn request_all(
        &self,
        cfg: &RemoteConfig,
        texts: &[String],
    ) -> anyhow::Result<Vec<Vec<f32>>> {
        let cached_dim = self.cached_dim();
        let expected_dim = if cached_dim == 0 {
            None
        } else {
            Some(cached_dim)
        };
        let mut out = Vec::with_capacity(texts.len());
        for batch in texts.chunks(MAX_BATCH) {
            out.extend(self.request_batch(cfg, batch, expected_dim).await?);
        }
        Ok(out)
    }

    async fn request_batch(
        &self,
        cfg: &RemoteConfig,
        batch: &[String],
        expected_dim: Option<usize>,
    ) -> anyhow::Result<Vec<Vec<f32>>> {
        let url = format!("{}/embeddings", cfg.base_url);
        let mut req = self
            .client
            .post(url)
            .timeout(self.request_timeout)
            .header(
                reqwest::header::USER_AGENT,
                crate::llm::http_client::user_agent(),
            )
            .json(&json!({ "model": cfg.model, "input": batch }));
        if let Some(key) = cfg.api_key.as_deref().filter(|k| !k.is_empty()) {
            req = req.bearer_auth(key);
        }
        let resp = req.send().await.map_err(|e| {
            if e.is_timeout() {
                anyhow::anyhow!("embedding request timed out")
            } else {
                anyhow::anyhow!("embedding request failed: {e}")
            }
        })?;
        let status = resp.status();
        let bytes = read_capped_body(resp, MAX_RESPONSE_BYTES).await?;
        if !status.is_success() {
            anyhow::bail!(
                "embedding service returned {status}: {}",
                String::from_utf8_lossy(&bytes)
            );
        }
        let parsed: EmbeddingsResponse = serde_json::from_slice(&bytes)
            .map_err(|e| anyhow::anyhow!("invalid embeddings response: {e}"))?;
        let mut data = parsed.data;
        if data.len() != batch.len() {
            anyhow::bail!("expected {} embedding(s), got {}", batch.len(), data.len());
        }
        data.sort_by_key(|d| d.index);
        let dim = expected_dim
            .or_else(|| data.first().map(|d| d.embedding.len()))
            .unwrap_or(0);
        for d in &data {
            if d.embedding.len() != dim {
                anyhow::bail!(
                    "embedding dimension mismatch: expected {dim}, got {}",
                    d.embedding.len()
                );
            }
        }
        Ok(data.into_iter().map(|d| d.embedding).collect())
    }
}

#[derive(Deserialize)]
struct EmbeddingsResponse {
    data: Vec<EmbeddingDatum>,
}

#[derive(Deserialize)]
struct EmbeddingDatum {
    embedding: Vec<f32>,
    index: usize,
}

/// Reads up to `max_bytes` of `resp`'s body, erroring out the moment that
/// is exceeded instead of buffering an unbounded amount first.
async fn read_capped_body(resp: reqwest::Response, max_bytes: usize) -> anyhow::Result<Bytes> {
    let mut buf = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| anyhow::anyhow!("reading embedding response failed: {e}"))?;
        buf.extend_from_slice(&chunk);
        if buf.len() > max_bytes {
            anyhow::bail!("embedding response exceeded {max_bytes} bytes");
        }
    }
    Ok(Bytes::from(buf))
}

#[async_trait]
impl Embedder for RemoteEmbedder {
    fn id(&self) -> String {
        match self.cached.read().unwrap().as_ref() {
            Some(c) => format!("remote:{}", c.model),
            None => "remote:unconfigured".to_string(),
        }
    }

    fn dim(&self) -> usize {
        self.cached_dim()
    }

    fn is_ready(&self) -> bool {
        self.cached_dim() != 0
    }

    async fn prepare(&self) -> anyhow::Result<bool> {
        Ok(self.ensure_ready().await?.is_some())
    }

    async fn embed_passages(&self, texts: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>> {
        let Some(cfg) = self.ensure_ready().await? else {
            anyhow::bail!("embedding is not configured");
        };
        self.request_all(&cfg, &texts).await
    }

    async fn embed_query(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        let vectors = self.embed_passages(vec![text.to_string()]).await?;
        vectors
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("no embedding returned for query"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_test_pool;
    use crate::llm::http_client::{build_client, HttpTimeouts};
    use serde_json::Value;
    use wiremock::matchers::{header_exists, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client() -> reqwest::Client {
        build_client(HttpTimeouts::default())
    }

    fn embedding_response(dims: &[Vec<f32>]) -> Value {
        let data: Vec<Value> = dims
            .iter()
            .enumerate()
            .map(|(i, v)| json!({ "embedding": v, "index": i }))
            .collect();
        json!({ "data": data })
    }

    async fn set_mode_remote(pool: &sqlx::SqlitePool, base_url: &str, model: &str) {
        db::settings::set(pool, "embedding.mode", &json!("remote"))
            .await
            .unwrap();
        db::settings::set(pool, "embedding.base_url", &json!(base_url))
            .await
            .unwrap();
        db::settings::set(pool, "embedding.model", &json!(model))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn not_configured_without_mode_or_model() {
        let pool = init_test_pool().await;
        let embedder = RemoteEmbedder::new(pool, client());
        assert!(!embedder.prepare().await.unwrap());
        assert_eq!(embedder.dim(), 0);
        assert!(!embedder.is_ready());
    }

    #[tokio::test]
    async fn mode_off_is_not_configured_even_with_a_model_set() {
        let pool = init_test_pool().await;
        db::settings::set(&pool, "embedding.mode", &json!("off"))
            .await
            .unwrap();
        db::settings::set(&pool, "embedding.base_url", &json!("http://unused"))
            .await
            .unwrap();
        db::settings::set(&pool, "embedding.model", &json!("some-model"))
            .await
            .unwrap();
        let embedder = RemoteEmbedder::new(pool, client());
        assert!(!embedder.prepare().await.unwrap());
    }

    #[tokio::test]
    async fn probe_learns_the_dimension_and_prepare_reports_ready() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(embedding_response(&[vec![0.1, 0.2, 0.3]])),
            )
            .mount(&server)
            .await;

        let pool = init_test_pool().await;
        set_mode_remote(&pool, &server.uri(), "test-model").await;
        let embedder = RemoteEmbedder::new(pool, client());

        assert!(embedder.prepare().await.unwrap());
        assert_eq!(embedder.dim(), 3);
        assert!(embedder.is_ready());
        assert_eq!(embedder.id(), "remote:test-model");
    }

    #[tokio::test]
    async fn request_carries_model_input_user_agent_and_bearer_auth() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .and(header_exists("authorization"))
            .respond_with(move |req: &wiremock::Request| {
                let ua = req
                    .headers
                    .get("user-agent")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                let body: Value = serde_json::from_slice(&req.body).unwrap();
                let auth = req
                    .headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                if ua.starts_with("tekmeris/")
                    && body["model"] == "test-model"
                    && (body["input"] == json!(["hello world"])
                        || body["input"] == json!([PROBE_TEXT]))
                    && auth == "Bearer secret-key"
                {
                    ResponseTemplate::new(200).set_body_json(embedding_response(&[vec![1.0, 0.0]]))
                } else {
                    ResponseTemplate::new(500)
                }
            })
            .mount(&server)
            .await;

        let pool = init_test_pool().await;
        db::settings::set(&pool, "embedding.mode", &json!("remote"))
            .await
            .unwrap();
        db::settings::set(&pool, "embedding.base_url", &json!(server.uri()))
            .await
            .unwrap();
        db::settings::set(&pool, "embedding.model", &json!("test-model"))
            .await
            .unwrap();
        db::settings::set(&pool, "embedding.api_key", &json!("secret-key"))
            .await
            .unwrap();
        let embedder = RemoteEmbedder::new(pool, client());

        let vec = embedder.embed_query("hello world").await.unwrap();
        assert_eq!(vec, vec![1.0, 0.0]);
    }

    #[tokio::test]
    async fn no_authorization_header_without_an_api_key() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(move |req: &wiremock::Request| {
                if req.headers.contains_key("authorization") {
                    ResponseTemplate::new(500)
                } else {
                    ResponseTemplate::new(200).set_body_json(embedding_response(&[vec![1.0]]))
                }
            })
            .mount(&server)
            .await;

        let pool = init_test_pool().await;
        set_mode_remote(&pool, &server.uri(), "test-model").await;
        let embedder = RemoteEmbedder::new(pool, client());
        embedder.embed_query("hi").await.unwrap();
    }

    #[tokio::test]
    async fn batches_larger_than_the_limit_are_split_and_reassembled_in_order() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(move |req: &wiremock::Request| {
                let body: Value = serde_json::from_slice(&req.body).unwrap();
                let inputs = body["input"].as_array().unwrap();
                assert!(inputs.len() <= 32, "batch should never exceed the cap");
                // Response array deliberately in reverse order relative to
                // the request, each entry still carrying its true `index`,
                // to prove the caller reorders by that field rather than
                // trusting array position.
                let data: Vec<Value> = inputs
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let text = v.as_str().unwrap();
                        json!({ "embedding": [text.len() as f32], "index": i })
                    })
                    .rev()
                    .collect();
                ResponseTemplate::new(200).set_body_json(json!({ "data": data }))
            })
            .mount(&server)
            .await;

        let pool = init_test_pool().await;
        set_mode_remote(&pool, &server.uri(), "test-model").await;
        let embedder = RemoteEmbedder::new(pool, client());
        // Probe first so the learned dimension (1, from the single-char
        // probe text's length-based fake embedding) doesn't collide with
        // the varying-length texts below (dimension must stay constant).
        embedder.prepare().await.unwrap();

        let texts: Vec<String> = (0..40).map(|i| "x".repeat(i % 5 + 1)).collect();
        let vectors = embedder.embed_passages(texts.clone()).await.unwrap();
        assert_eq!(vectors.len(), 40);
        for (text, vec) in texts.iter().zip(vectors.iter()) {
            assert_eq!(vec[0] as usize, text.len());
        }
    }

    #[tokio::test]
    async fn wrong_vector_count_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(embedding_response(&[vec![1.0, 0.0], vec![0.0, 1.0]])),
            )
            .mount(&server)
            .await;

        let pool = init_test_pool().await;
        set_mode_remote(&pool, &server.uri(), "test-model").await;
        let embedder = RemoteEmbedder::new(pool, client());
        let err = embedder.embed_query("only one input").await.unwrap_err();
        assert!(err.to_string().contains("expected 1"));
    }

    #[tokio::test]
    async fn wrong_dimension_after_the_first_probe_is_an_error() {
        let server = MockServer::start().await;
        let call = std::sync::atomic::AtomicUsize::new(0);
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(move |_req: &wiremock::Request| {
                let n = call.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if n == 0 {
                    ResponseTemplate::new(200)
                        .set_body_json(embedding_response(&[vec![1.0, 0.0, 0.0]]))
                } else {
                    ResponseTemplate::new(200).set_body_json(embedding_response(&[vec![1.0, 0.0]]))
                }
            })
            .mount(&server)
            .await;

        let pool = init_test_pool().await;
        set_mode_remote(&pool, &server.uri(), "test-model").await;
        let embedder = RemoteEmbedder::new(pool, client());
        assert!(embedder.prepare().await.unwrap());
        assert_eq!(embedder.dim(), 3);

        let err = embedder.embed_query("hi").await.unwrap_err();
        assert!(err.to_string().contains("dimension mismatch"));
    }

    #[tokio::test]
    async fn model_change_triggers_a_new_probe() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(move |req: &wiremock::Request| {
                let body: Value = serde_json::from_slice(&req.body).unwrap();
                let dim = if body["model"] == "model-a" { 3 } else { 5 };
                ResponseTemplate::new(200).set_body_json(embedding_response(&[vec![0.0; dim]]))
            })
            .mount(&server)
            .await;

        let pool = init_test_pool().await;
        set_mode_remote(&pool, &server.uri(), "model-a").await;
        let embedder = RemoteEmbedder::new(pool.clone(), client());
        assert!(embedder.prepare().await.unwrap());
        assert_eq!(embedder.dim(), 3);

        db::settings::set(&pool, "embedding.model", &json!("model-b"))
            .await
            .unwrap();
        assert!(embedder.prepare().await.unwrap());
        assert_eq!(embedder.dim(), 5);
        assert_eq!(embedder.id(), "remote:model-b");
    }

    #[tokio::test]
    async fn unreachable_server_makes_prepare_err() {
        let pool = init_test_pool().await;
        set_mode_remote(&pool, "http://127.0.0.1:1", "test-model").await;
        let embedder = RemoteEmbedder::with_timeout(pool, client(), Duration::from_millis(200));
        let err = embedder.prepare().await.unwrap_err();
        assert!(!err.to_string().is_empty());
        assert!(!embedder.is_ready());
    }

    #[tokio::test]
    async fn request_times_out_quickly_with_a_short_timeout() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(embedding_response(&[vec![1.0]]))
                    .set_delay(Duration::from_secs(5)),
            )
            .mount(&server)
            .await;

        let pool = init_test_pool().await;
        set_mode_remote(&pool, &server.uri(), "test-model").await;
        let embedder = RemoteEmbedder::with_timeout(pool, client(), Duration::from_millis(100));
        let err = embedder.prepare().await.unwrap_err();
        assert!(err.to_string().contains("timed out"));
    }

    #[tokio::test]
    async fn falls_back_to_the_llm_providers_base_url_and_key_when_unset() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .and(header_exists("authorization"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(embedding_response(&[vec![1.0, 2.0]])),
            )
            .mount(&server)
            .await;

        let pool = init_test_pool().await;
        db::providers::create(
            &pool,
            "LM Studio",
            "openai_compat",
            &server.uri(),
            Some("key-1"),
        )
        .await
        .unwrap();
        db::settings::set(&pool, "embedding.model", &json!("test-model"))
            .await
            .unwrap();
        let embedder = RemoteEmbedder::new(pool, client());

        assert!(embedder.prepare().await.unwrap());
        assert_eq!(embedder.dim(), 2);
    }

    #[tokio::test]
    async fn mode_and_configured_reports_off() {
        let pool = init_test_pool().await;
        db::settings::set(&pool, "embedding.mode", &json!("off"))
            .await
            .unwrap();
        let (mode, configured) = mode_and_configured(&pool).await.unwrap();
        assert_eq!(mode, "off");
        assert!(!configured);
    }

    #[tokio::test]
    async fn mode_and_configured_reports_remote_default_and_unconfigured() {
        let pool = init_test_pool().await;
        let (mode, configured) = mode_and_configured(&pool).await.unwrap();
        assert_eq!(mode, "remote");
        assert!(!configured);
    }

    #[tokio::test]
    async fn mode_and_configured_reports_remote_configured() {
        let pool = init_test_pool().await;
        set_mode_remote(&pool, "http://example.invalid", "test-model").await;
        let (mode, configured) = mode_and_configured(&pool).await.unwrap();
        assert_eq!(mode, "remote");
        assert!(configured);
    }

    #[tokio::test]
    async fn debug_output_never_contains_the_api_key() {
        let pool = init_test_pool().await;
        db::settings::set(&pool, "embedding.api_key", &json!("super-secret-key"))
            .await
            .unwrap();
        let embedder = RemoteEmbedder::new(pool, client());
        let debug = format!("{embedder:?}");
        assert!(!debug.contains("super-secret-key"));
    }
}
