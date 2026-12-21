//! Real local embedding/reranking models via `fastembed` (ONNX Runtime).
//! Gated behind the `local-embeddings` feature so plain `tekmeris-core`
//! builds and tests never need to touch ONNX or download anything.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::embed::{Embedder, Reranker};
use super::model_store::{self, DownloadOptions};

/// Deliberately small: a bigger batch means a bigger single ONNX Runtime
/// allocation (proportional to `batch_size * max_token_length`), and the
/// CPU arena underneath never shrinks back down once it has grown for one
/// batch. Keeping batches small keeps that high-water mark small too,
/// even for a document with thousands of chunks.
const BATCH_SIZE: usize = 8;
const RERANK_BATCH_SIZE: usize = 8;

/// Hard cap on tokenised input length for both the embedder and the
/// reranker. Without this, one unusually long chunk silently drags the
/// whole batch's padding (and memory) up with it.
const MAX_TOKEN_LENGTH: usize = 512;

/// Hard cap on how many characters of a candidate document are ever handed
/// to the reranker. The reranker only needs enough text to judge
/// relevance, not the whole chunk; this keeps its batches small even when
/// `chunks.text` is unusually long.
const RERANK_MAX_DOC_CHARS: usize = 2_000;

fn truncate_for_rerank(text: &str) -> String {
    if text.chars().count() <= RERANK_MAX_DOC_CHARS {
        return text.to_string();
    }
    text.chars().take(RERANK_MAX_DOC_CHARS).collect()
}

/// Explicitly registers the CPU execution provider with its arena
/// allocator turned off. Leaving `execution_providers` empty (the
/// `fastembed` default) makes ONNX Runtime register its own built-in CPU
/// provider instead, arena enabled - and that arena is what grows with
/// every new input shape a batch brings and never shrinks back down, the
/// root cause of unbounded memory growth on a long document.
fn arena_free_cpu_provider() -> Vec<::ort::ep::ExecutionProviderDispatch> {
    vec![::ort::ep::CPU::default()
        .with_arena_allocator(false)
        .build()]
}

/// Files every text embedding/reranking model in `fastembed` needs besides
/// its own weight file(s): see `fastembed::common::load_tokenizer_hf_hub`,
/// which always fetches exactly these four, regardless of model.
const TOKENIZER_FILES: [&str; 4] = [
    "tokenizer.json",
    "config.json",
    "special_tokens_map.json",
    "tokenizer_config.json",
];

fn files_for(model_file: &str, additional_files: &[String]) -> Vec<String> {
    let mut files = Vec::with_capacity(1 + additional_files.len() + TOKENIZER_FILES.len());
    files.push(model_file.to_string());
    files.extend(additional_files.iter().cloned());
    files.extend(TOKENIZER_FILES.iter().map(|f| f.to_string()));
    files
}

/// Blocks the download library from ever sending the user's Hugging Face
/// credential, as far as it can be blocked without touching `HOME` (the
/// same core also runs inside the desktop app, where `HOME` is shared
/// with everything else the process does).
///
/// `fastembed`/`hf-hub` look for a token in two places: a `token` file
/// under `HF_HOME` (empty here, since this directory never holds one),
/// and, when that comes up empty, the real credential file under the
/// user's home directory (`~/.cache/huggingface/token`). There is no
/// switch to turn the second lookup off; the library still reads that
/// file if it exists. What this function *can* do, and does, is make
/// sure a credential read that way can never reach the real hub: it
/// points `HF_ENDPOINT` at a dead local address, so the one place a stray
/// token could be sent to is `127.0.0.1:9`, nothing reachable. On top of
/// that, we never let the library download anything itself in the first
/// place (see `model_store`), so in practice this fallback read-and-send
/// path is never exercised.
///
/// Has to be set once at startup, before the first model is loaded.
pub fn confine_hf_downloads(models_dir: &Path) -> PathBuf {
    let _ = std::fs::create_dir_all(models_dir);
    // SAFETY: called once while the state is being built, before any model
    // is loaded; nothing else in this process reads or writes these
    // variables.
    unsafe {
        std::env::set_var("HF_HOME", models_dir);
        std::env::remove_var("HF_TOKEN");
        std::env::set_var("HF_ENDPOINT", "http://127.0.0.1:9");
        std::env::set_var("HF_HUB_OFFLINE", "1");
    }
    models_dir.to_path_buf()
}

fn parse_embedding_model(name: &str) -> anyhow::Result<(::fastembed::EmbeddingModel, usize)> {
    match name {
        "multilingual-e5-small" => Ok((::fastembed::EmbeddingModel::MultilingualE5Small, 384)),
        "multilingual-e5-base" => Ok((::fastembed::EmbeddingModel::MultilingualE5Base, 768)),
        "multilingual-e5-large" => Ok((::fastembed::EmbeddingModel::MultilingualE5Large, 1024)),
        "bge-m3" => Ok((::fastembed::EmbeddingModel::BGEM3, 1024)),
        other => anyhow::bail!(
            "unknown embedding model '{other}'; valid values: multilingual-e5-small, multilingual-e5-base, multilingual-e5-large, bge-m3"
        ),
    }
}

fn parse_reranker_model(name: &str) -> anyhow::Result<::fastembed::RerankerModel> {
    match name {
        "bge-reranker-v2-m3" => Ok(::fastembed::RerankerModel::BGERerankerV2M3),
        "jina-reranker-v2-base-multilingual" => {
            Ok(::fastembed::RerankerModel::JINARerankerV2BaseMultilingual)
        }
        "bge-reranker-base" => Ok(::fastembed::RerankerModel::BGERerankerBase),
        other => anyhow::bail!(
            "unknown reranker model '{other}'; valid values: bge-reranker-v2-m3, jina-reranker-v2-base-multilingual, bge-reranker-base"
        ),
    }
}

/// e5 models expect `"query: "`/`"passage: "` prefixes on the raw text;
/// other supported models don't.
fn needs_e5_prefix(model: &::fastembed::EmbeddingModel) -> bool {
    matches!(
        model,
        ::fastembed::EmbeddingModel::MultilingualE5Small
            | ::fastembed::EmbeddingModel::MultilingualE5Base
            | ::fastembed::EmbeddingModel::MultilingualE5Large
    )
}

pub struct FastEmbedder {
    model_name: String,
    model: ::fastembed::EmbeddingModel,
    dim: usize,
    cache_dir: PathBuf,
    inner: Arc<Mutex<Option<::fastembed::TextEmbedding>>>,
    /// Mirrors "the model is loaded" without ever touching `inner`'s
    /// mutex, so [`Embedder::is_ready`] (polled by `GET /retrieval/status`)
    /// never has to wait behind a long-running indexing batch.
    loaded: Arc<AtomicBool>,
}

impl FastEmbedder {
    pub fn new(model_name: &str, cache_dir: PathBuf) -> anyhow::Result<Self> {
        let (model, dim) = parse_embedding_model(model_name)?;
        Ok(Self {
            model_name: model_name.to_string(),
            model,
            dim,
            cache_dir,
            inner: Arc::new(Mutex::new(None)),
            loaded: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Loads the model if it isn't already, then releases the lock. Split
    /// out from the actual embedding calls so those can take the lock
    /// per-batch instead of for the whole request: a long indexing job
    /// must never make a concurrent query wait for all of its batches.
    fn ensure_loaded(
        inner: &Mutex<Option<::fastembed::TextEmbedding>>,
        loaded: &AtomicBool,
        model: ::fastembed::EmbeddingModel,
        cache_dir: &std::path::Path,
    ) -> anyhow::Result<()> {
        let mut guard = inner.lock().expect("fastembed mutex poisoned");
        if guard.is_none() {
            let model_info = ::fastembed::TextEmbedding::get_model_info(&model)
                .map_err(|e| anyhow::anyhow!(e))?;
            let files = files_for(&model_info.model_file, &model_info.additional_files);
            let repo_id = model_info.model_code.clone();
            tokio::runtime::Handle::current()
                .block_on(model_store::ensure_model_cached(
                    cache_dir,
                    &repo_id,
                    &files,
                    &DownloadOptions::default(),
                ))
                .map_err(|e| anyhow::anyhow!("Modell konnte nicht heruntergeladen werden: {e}"))?;

            let options = ::fastembed::TextInitOptions::new(model)
                .with_cache_dir(cache_dir.to_path_buf())
                .with_max_length(MAX_TOKEN_LENGTH)
                .with_execution_providers(arena_free_cpu_provider())
                .with_intra_threads(2);
            let embedding =
                ::fastembed::TextEmbedding::try_new(options).map_err(|e| anyhow::anyhow!(e))?;
            *guard = Some(embedding);
            loaded.store(true, Ordering::Release);
        }
        Ok(())
    }

    /// Embeds `prepared` in small batches, re-taking the lock for each
    /// one so a query embedding queued behind a long indexing job only
    /// ever waits for one batch, not the whole document. Batches are
    /// built from texts sorted by length first (and restored to the
    /// caller's order afterwards): the embedder pads every text in a
    /// batch to the longest one in it, so grouping similar lengths keeps
    /// that padding - and with it the per-batch tensor size - small.
    fn embed_in_batches(
        inner: &Mutex<Option<::fastembed::TextEmbedding>>,
        prepared: &[String],
    ) -> anyhow::Result<Vec<Vec<f32>>> {
        let mut order: Vec<usize> = (0..prepared.len()).collect();
        order.sort_by_key(|&i| prepared[i].len());

        let mut out: Vec<Vec<f32>> = vec![Vec::new(); prepared.len()];
        for batch_indices in order.chunks(BATCH_SIZE) {
            let batch: Vec<&str> = batch_indices
                .iter()
                .map(|&i| prepared[i].as_str())
                .collect();
            let vectors = {
                let mut guard = inner.lock().expect("fastembed mutex poisoned");
                let embedding = guard.as_mut().expect("ensure_loaded was called first");
                embedding
                    .embed(batch, None)
                    .map_err(|e| anyhow::anyhow!(e))?
            };
            for (&i, vector) in batch_indices.iter().zip(vectors) {
                out[i] = vector;
            }
        }
        Ok(out)
    }
}

#[async_trait]
impl Embedder for FastEmbedder {
    fn id(&self) -> String {
        self.model_name.clone()
    }

    fn dim(&self) -> usize {
        self.dim
    }

    async fn embed_passages(&self, texts: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>> {
        let inner = self.inner.clone();
        let loaded = self.loaded.clone();
        let model = self.model.clone();
        let cache_dir = self.cache_dir.clone();
        let prepared: Vec<String> = if needs_e5_prefix(&model) {
            texts.iter().map(|t| format!("passage: {t}")).collect()
        } else {
            texts
        };
        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<Vec<f32>>> {
            Self::ensure_loaded(&inner, &loaded, model, &cache_dir)?;
            Self::embed_in_batches(&inner, &prepared)
        })
        .await?
    }

    async fn embed_query(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        let inner = self.inner.clone();
        let loaded = self.loaded.clone();
        let model = self.model.clone();
        let cache_dir = self.cache_dir.clone();
        let prepared = if needs_e5_prefix(&model) {
            format!("query: {text}")
        } else {
            text.to_string()
        };
        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<f32>> {
            Self::ensure_loaded(&inner, &loaded, model, &cache_dir)?;
            let mut vectors = Self::embed_in_batches(&inner, std::slice::from_ref(&prepared))?;
            vectors
                .pop()
                .ok_or_else(|| anyhow::anyhow!("embedding model returned no vector"))
        })
        .await?
    }

    fn is_ready(&self) -> bool {
        self.loaded.load(Ordering::Acquire)
    }
}

pub struct FastReranker {
    model_name: String,
    model: ::fastembed::RerankerModel,
    cache_dir: PathBuf,
    inner: Arc<Mutex<Option<::fastembed::TextRerank>>>,
    loaded: Arc<AtomicBool>,
}

impl FastReranker {
    pub fn new(model_name: &str, cache_dir: PathBuf) -> anyhow::Result<Self> {
        let model = parse_reranker_model(model_name)?;
        Ok(Self {
            model_name: model_name.to_string(),
            model,
            cache_dir,
            inner: Arc::new(Mutex::new(None)),
            loaded: Arc::new(AtomicBool::new(false)),
        })
    }

    fn ensure_loaded(
        inner: &Mutex<Option<::fastembed::TextRerank>>,
        loaded: &AtomicBool,
        model: ::fastembed::RerankerModel,
        cache_dir: &std::path::Path,
    ) -> anyhow::Result<()> {
        let mut guard = inner.lock().expect("fastembed mutex poisoned");
        if guard.is_none() {
            let model_info = ::fastembed::TextRerank::get_model_info(&model);
            let files = files_for(&model_info.model_file, &model_info.additional_files);
            let repo_id = model_info.model_code.clone();
            tokio::runtime::Handle::current()
                .block_on(model_store::ensure_model_cached(
                    cache_dir,
                    &repo_id,
                    &files,
                    &DownloadOptions::default(),
                ))
                .map_err(|e| {
                    anyhow::anyhow!("Reranker-Modell konnte nicht heruntergeladen werden: {e}")
                })?;

            let options = ::fastembed::RerankInitOptions::new(model)
                .with_cache_dir(cache_dir.to_path_buf())
                .with_max_length(MAX_TOKEN_LENGTH)
                .with_execution_providers(arena_free_cpu_provider());
            let reranker =
                ::fastembed::TextRerank::try_new(options).map_err(|e| anyhow::anyhow!(e))?;
            *guard = Some(reranker);
            loaded.store(true, Ordering::Release);
        }
        Ok(())
    }
}

#[async_trait]
impl Reranker for FastReranker {
    fn id(&self) -> String {
        self.model_name.clone()
    }

    async fn rerank(&self, query: &str, documents: Vec<String>) -> anyhow::Result<Vec<f32>> {
        let inner = self.inner.clone();
        let loaded = self.loaded.clone();
        let model = self.model.clone();
        let cache_dir = self.cache_dir.clone();
        let query = query.to_string();
        let doc_count = documents.len();
        let truncated: Vec<String> = documents.iter().map(|d| truncate_for_rerank(d)).collect();
        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<f32>> {
            Self::ensure_loaded(&inner, &loaded, model, &cache_dir)?;

            let mut scores = vec![0.0f32; doc_count];
            // Re-takes the lock for every small batch (not once for the
            // whole candidate list) so a batch's ONNX Runtime allocation
            // stays small and a concurrent caller never waits behind the
            // full list.
            for (offset, batch) in truncated.chunks(RERANK_BATCH_SIZE).enumerate() {
                let doc_refs: Vec<&str> = batch.iter().map(|d| d.as_str()).collect();
                let results = {
                    let mut guard = inner.lock().expect("fastembed mutex poisoned");
                    let reranker = guard.as_mut().expect("ensure_loaded was called first");
                    reranker
                        .rerank(query.as_str(), doc_refs, false, Some(RERANK_BATCH_SIZE))
                        .map_err(|e| anyhow::anyhow!(e))?
                };
                let base = offset * RERANK_BATCH_SIZE;
                for result in results {
                    scores[base + result.index] = result.score;
                }
            }
            Ok(scores)
        })
        .await?
    }

    fn is_ready(&self) -> bool {
        self.loaded.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confine_hf_downloads_creates_an_empty_dir_with_no_token_file() {
        let _guard = super::model_store::ENV_TEST_LOCK.lock().unwrap();
        let tmp =
            std::env::temp_dir().join(format!("tekmeris-hf-confine-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let safe_home = confine_hf_downloads(&tmp);
        assert!(safe_home.starts_with(&tmp));
        assert!(safe_home.is_dir());
        assert!(!safe_home.join("token").exists());
        assert_eq!(std::env::var("HF_HOME").unwrap(), tmp.to_str().unwrap());
        assert!(std::env::var("HF_TOKEN").is_err());
        assert_eq!(std::env::var("HF_ENDPOINT").unwrap(), "http://127.0.0.1:9");
        assert_eq!(std::env::var("HF_HUB_OFFLINE").unwrap(), "1");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_known_embedding_model_names() {
        assert!(parse_embedding_model("multilingual-e5-small").is_ok());
        assert!(parse_embedding_model("bge-m3").is_ok());
        assert!(parse_embedding_model("not-a-model").is_err());
    }

    #[test]
    fn parses_known_reranker_model_names() {
        assert!(parse_reranker_model("bge-reranker-v2-m3").is_ok());
        assert!(parse_reranker_model("jina-reranker-v2-base-multilingual").is_ok());
        assert!(parse_reranker_model("bge-reranker-base").is_ok());
        assert!(parse_reranker_model("not-a-model").is_err());
    }

    /// Downloads and loads the real small embedding model. Not run as
    /// part of the normal suite; run manually with `cargo test --features
    /// local-embeddings -- --ignored real_small_embedding_model_loads_and_embeds`.
    #[tokio::test]
    #[ignore]
    async fn real_small_embedding_model_loads_and_embeds() {
        let cache_dir = std::env::temp_dir().join("tekmeris-fastembed-manual-test-cache");
        let embedder = FastEmbedder::new("multilingual-e5-small", cache_dir).unwrap();
        let vectors = embedder
            .embed_passages(vec!["hallo welt".to_string()])
            .await
            .unwrap();
        assert_eq!(vectors.len(), 1);
        assert_eq!(vectors[0].len(), embedder.dim());
    }

    #[cfg(unix)]
    fn peak_rss_bytes() -> u64 {
        // SAFETY: `rusage` is a plain-old-data struct and `getrusage` only
        // ever writes into it.
        let usage = unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            libc::getrusage(libc::RUSAGE_SELF, &mut usage);
            usage
        };
        // `ru_maxrss` is already bytes on macOS, kilobytes on Linux.
        let raw = usage.ru_maxrss as u64;
        if cfg!(target_os = "macos") {
            raw
        } else {
            raw * 1024
        }
    }

    /// Builds 700 passages of varied, deterministic length (300-1500
    /// characters) so no two batches look alike, the way a real long
    /// document's chunks would.
    fn long_document_passages() -> Vec<String> {
        (0..700)
            .map(|i| {
                let len = 300 + (i * 37) % 1200;
                let filler = format!("wort{i} ");
                let repeats = len / filler.len() + 1;
                filler.repeat(repeats).chars().take(len).collect()
            })
            .collect()
    }

    /// Embeds a 700-passage document with the real small embedding model
    /// and asserts the process's peak RSS stays well under what the
    /// unbounded batch size used to drive it to. Not run as part of the
    /// normal suite - downloads the model (~120 MB) on first run; run
    /// manually with `cargo test --features local-embeddings -- --ignored
    /// embedding_a_large_document_stays_within_memory_bounds`.
    // The guard only serialises tests that change the process environment.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    #[ignore]
    async fn embedding_a_large_document_stays_within_memory_bounds() {
        let _guard = super::model_store::ENV_TEST_LOCK.lock().unwrap();
        let cache_dir = std::env::temp_dir().join("tekmeris-fastembed-memory-test-cache");
        confine_hf_downloads(&cache_dir);

        let embedder = FastEmbedder::new("multilingual-e5-small", cache_dir).unwrap();
        let vectors = embedder
            .embed_passages(long_document_passages())
            .await
            .unwrap();
        assert_eq!(vectors.len(), 700);

        let peak = peak_rss_bytes();
        let bound = 3 * 1024 * 1024 * 1024u64;
        eprintln!(
            "peak RSS after embedding 700 passages: {peak} bytes ({} MiB)",
            peak / (1024 * 1024)
        );
        assert!(
            peak < bound,
            "peak RSS {peak} bytes exceeds the 3 GiB bound"
        );
    }
}
