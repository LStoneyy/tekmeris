//! Caches the parsed law index as a JSON file, refreshed when stale. A
//! failed refresh falls back to whatever is cached, however old, rather
//! than leaving `search_laws`/`GET /api/laws` empty.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::provider::{IndexError, LawProvider};
use super::types::LawIndexEntry;
use crate::db::now_rfc3339;

pub const DEFAULT_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The index cache path for a server whose uploaded-file store is
/// `files_dir` (i.e. `<data_dir>/cache/laws/index.json`, sitting next to
/// `files_dir` under the same data directory).
pub fn default_index_cache_path(files_dir: &Path) -> PathBuf {
    files_dir
        .parent()
        .unwrap_or(files_dir)
        .join("cache")
        .join("laws")
        .join("index.json")
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheFile {
    fetched_at: String,
    entries: Vec<LawIndexEntry>,
}

fn age(fetched_at: &str) -> Option<Duration> {
    let fetched = chrono::DateTime::parse_from_rfc3339(fetched_at).ok()?;
    let now = chrono::Utc::now();
    (now - fetched.with_timezone(&chrono::Utc)).to_std().ok()
}

async fn read_cache(path: &Path) -> Option<CacheFile> {
    let bytes = tokio::fs::read(path).await.ok()?;
    serde_json::from_slice(&bytes).ok()
}

async fn write_cache(path: &Path, entries: &[LawIndexEntry]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let file = CacheFile {
        fetched_at: now_rfc3339(),
        entries: entries.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&file).unwrap_or_default();
    tokio::fs::write(path, bytes).await
}

/// Returns the law index, from `path` if it is fresh enough, otherwise by
/// calling `provider.index()` and refreshing the cache file. Falls back
/// to a stale cache if the refresh fails, and only returns `Err` when
/// there is no cache at all and the refresh also failed.
pub async fn load_or_refresh_index(
    provider: &dyn LawProvider,
    path: &Path,
    max_age: Duration,
) -> Result<Vec<LawIndexEntry>, IndexError> {
    let cached = read_cache(path).await;
    if let Some(cache) = &cached {
        if age(&cache.fetched_at).is_some_and(|a| a < max_age) {
            return Ok(cache.entries.clone());
        }
    }

    match provider.index().await {
        Ok(entries) => {
            if let Err(err) = write_cache(path, &entries).await {
                tracing::warn!(error = %err, "failed to write law index cache");
            }
            Ok(entries)
        }
        Err(err) => {
            if let Some(cache) = cached {
                tracing::warn!(error = %err, "law index refresh failed, using stale cache");
                Ok(cache.entries)
            } else {
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::super::provider::FetchLawError;
    use super::super::types::LawDocument;

    struct FakeProvider {
        calls: Arc<AtomicUsize>,
        result: Result<Vec<LawIndexEntry>, String>,
    }

    #[async_trait]
    impl LawProvider for FakeProvider {
        async fn index(&self) -> Result<Vec<LawIndexEntry>, IndexError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.result
                .clone()
                .map_err(|_| IndexError::Network("boom".into()))
        }
        async fn fetch(&self, _slug: &str) -> Result<LawDocument, FetchLawError> {
            unimplemented!()
        }
    }

    fn entry(slug: &str) -> LawIndexEntry {
        LawIndexEntry {
            slug: slug.to_string(),
            title: slug.to_string(),
        }
    }

    #[tokio::test]
    async fn fetches_and_caches_when_no_cache_file_exists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.json");
        let calls = Arc::new(AtomicUsize::new(0));
        let provider = FakeProvider {
            calls: calls.clone(),
            result: Ok(vec![entry("bgb")]),
        };

        let entries = load_or_refresh_index(&provider, &path, DEFAULT_MAX_AGE)
            .await
            .unwrap();
        assert_eq!(entries, vec![entry("bgb")]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(path.exists());
    }

    #[tokio::test]
    async fn fresh_cache_is_used_without_calling_the_provider() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.json");
        write_cache(&path, &[entry("ustg_1980")]).await.unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let provider = FakeProvider {
            calls: calls.clone(),
            result: Ok(vec![entry("bgb")]),
        };

        let entries = load_or_refresh_index(&provider, &path, DEFAULT_MAX_AGE)
            .await
            .unwrap();
        assert_eq!(entries, vec![entry("ustg_1980")]);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn stale_cache_triggers_a_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.json");
        let stale = CacheFile {
            fetched_at: "2000-01-01T00:00:00Z".to_string(),
            entries: vec![entry("old")],
        };
        tokio::fs::write(&path, serde_json::to_vec(&stale).unwrap())
            .await
            .unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let provider = FakeProvider {
            calls: calls.clone(),
            result: Ok(vec![entry("fresh")]),
        };

        let entries = load_or_refresh_index(&provider, &path, DEFAULT_MAX_AGE)
            .await
            .unwrap();
        assert_eq!(entries, vec![entry("fresh")]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_failed_refresh_falls_back_to_the_stale_cache() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.json");
        let stale = CacheFile {
            fetched_at: "2000-01-01T00:00:00Z".to_string(),
            entries: vec![entry("old")],
        };
        tokio::fs::write(&path, serde_json::to_vec(&stale).unwrap())
            .await
            .unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let provider = FakeProvider {
            calls,
            result: Err("boom".to_string()),
        };

        let entries = load_or_refresh_index(&provider, &path, DEFAULT_MAX_AGE)
            .await
            .unwrap();
        assert_eq!(entries, vec![entry("old")]);
    }

    #[tokio::test]
    async fn a_failed_refresh_without_any_cache_propagates_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.json");
        let provider = FakeProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            result: Err("boom".to_string()),
        };

        let err = load_or_refresh_index(&provider, &path, DEFAULT_MAX_AGE)
            .await
            .unwrap_err();
        assert!(matches!(err, IndexError::Network(_)));
    }
}
