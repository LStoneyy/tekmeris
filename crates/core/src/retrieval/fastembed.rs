//! Real local embedding/reranking models via `fastembed` (ONNX Runtime).
//! Gated behind the `local-embeddings` feature so plain `tekmeris-core`
//! builds and tests never need to touch ONNX or download anything.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::embed::{Embedder, Reranker};
use super::model_store::{self, DownloadOptions};

const BATCH_SIZE: usize = 32;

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
        })
    }

    fn with_loaded_model<T>(
        inner: &Mutex<Option<::fastembed::TextEmbedding>>,
        model: ::fastembed::EmbeddingModel,
        cache_dir: &std::path::Path,
        f: impl FnOnce(&mut ::fastembed::TextEmbedding) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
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

            let options =
                ::fastembed::TextInitOptions::new(model).with_cache_dir(cache_dir.to_path_buf());
            let embedding =
                ::fastembed::TextEmbedding::try_new(options).map_err(|e| anyhow::anyhow!(e))?;
            *guard = Some(embedding);
        }
        f(guard.as_mut().expect("just initialised"))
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
        let model = self.model.clone();
        let cache_dir = self.cache_dir.clone();
        let prepared: Vec<String> = if needs_e5_prefix(&model) {
            texts.iter().map(|t| format!("passage: {t}")).collect()
        } else {
            texts
        };
        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<Vec<f32>>> {
            Self::with_loaded_model(&inner, model, &cache_dir, |embedding| {
                let mut out = Vec::with_capacity(prepared.len());
                for batch in prepared.chunks(BATCH_SIZE) {
                    let vectors = embedding
                        .embed(batch, None)
                        .map_err(|e| anyhow::anyhow!(e))?;
                    out.extend(vectors);
                }
                Ok(out)
            })
        })
        .await?
    }

    async fn embed_query(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        let inner = self.inner.clone();
        let model = self.model.clone();
        let cache_dir = self.cache_dir.clone();
        let prepared = if needs_e5_prefix(&model) {
            format!("query: {text}")
        } else {
            text.to_string()
        };
        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<f32>> {
            Self::with_loaded_model(&inner, model, &cache_dir, |embedding| {
                let mut vectors = embedding
                    .embed(vec![prepared], None)
                    .map_err(|e| anyhow::anyhow!(e))?;
                vectors
                    .pop()
                    .ok_or_else(|| anyhow::anyhow!("embedding model returned no vector"))
            })
        })
        .await?
    }

    fn is_ready(&self) -> bool {
        self.inner
            .lock()
            .expect("fastembed mutex poisoned")
            .is_some()
    }
}

pub struct FastReranker {
    model_name: String,
    model: ::fastembed::RerankerModel,
    cache_dir: PathBuf,
    inner: Arc<Mutex<Option<::fastembed::TextRerank>>>,
}

impl FastReranker {
    pub fn new(model_name: &str, cache_dir: PathBuf) -> anyhow::Result<Self> {
        let model = parse_reranker_model(model_name)?;
        Ok(Self {
            model_name: model_name.to_string(),
            model,
            cache_dir,
            inner: Arc::new(Mutex::new(None)),
        })
    }
}

#[async_trait]
impl Reranker for FastReranker {
    fn id(&self) -> String {
        self.model_name.clone()
    }

    async fn rerank(&self, query: &str, documents: Vec<String>) -> anyhow::Result<Vec<f32>> {
        let inner = self.inner.clone();
        let model = self.model.clone();
        let cache_dir = self.cache_dir.clone();
        let query = query.to_string();
        let doc_count = documents.len();
        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<f32>> {
            let mut guard = inner.lock().expect("fastembed mutex poisoned");
            if guard.is_none() {
                let model_info = ::fastembed::TextRerank::get_model_info(&model);
                let files = files_for(&model_info.model_file, &model_info.additional_files);
                let repo_id = model_info.model_code.clone();
                tokio::runtime::Handle::current()
                    .block_on(model_store::ensure_model_cached(
                        &cache_dir,
                        &repo_id,
                        &files,
                        &DownloadOptions::default(),
                    ))
                    .map_err(|e| {
                        anyhow::anyhow!("Reranker-Modell konnte nicht heruntergeladen werden: {e}")
                    })?;

                let options = ::fastembed::RerankInitOptions::new(model).with_cache_dir(cache_dir);
                let reranker =
                    ::fastembed::TextRerank::try_new(options).map_err(|e| anyhow::anyhow!(e))?;
                *guard = Some(reranker);
            }
            let reranker = guard.as_mut().expect("just initialised");
            let doc_refs: Vec<&str> = documents.iter().map(|d| d.as_str()).collect();
            let results = reranker
                .rerank(query.as_str(), doc_refs, false, Some(BATCH_SIZE))
                .map_err(|e| anyhow::anyhow!(e))?;
            let mut scores = vec![0.0f32; doc_count];
            for result in results {
                scores[result.index] = result.score;
            }
            Ok(scores)
        })
        .await?
    }

    fn is_ready(&self) -> bool {
        self.inner
            .lock()
            .expect("fastembed mutex poisoned")
            .is_some()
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
}
