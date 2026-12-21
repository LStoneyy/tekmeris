use std::path::Path;

use async_trait::async_trait;
use futures::FutureExt;
use serde_json::json;
use sqlx::SqlitePool;

use super::chunking::{chunk_document, ChunkOptions};
use super::ingest::SourceKind;
use crate::db::sources::{self, SourceRecord};
use crate::state::AppState;

/// Hard ceiling on an uploaded file's size.
pub const MAX_UPLOAD_BYTES: usize = 100 * 1024 * 1024;

/// Hard ceiling on how many chunks a single source may produce. Without
/// this, one unusually large document (e.g. a 660 000-character PDF) can
/// hand the embedder thousands of batches to work through, driving the
/// process's memory and the time until the source is usable arbitrarily
/// high. A source past the limit fails outright instead of silently
/// being truncated, so the user knows to split it up.
pub const MAX_CHUNKS_PER_SOURCE: usize = 3_000;

/// Checks a freshly chunked document against `limit`, returning the
/// German failure message `ingest_source` should record when it's over.
/// Split out from `ingest_source` so tests can exercise the limit itself
/// with a small, fast `limit` instead of generating 3 000+ chunks.
fn chunk_limit_error(chunk_count: usize, limit: usize) -> Option<String> {
    if chunk_count > limit {
        Some(format!(
            "Die Quelle ist zu groß (mehr als {limit} Abschnitte)."
        ))
    } else {
        None
    }
}

#[derive(Debug, thiserror::Error)]
pub enum UploadError {
    #[error("unsupported file type")]
    UnsupportedKind,
    #[error("file too large")]
    TooLarge,
    #[error("database error: {0}")]
    Db(#[from] crate::db::DbError),
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
}

/// Hook that gets a source's freshly stored chunks indexed for retrieval
/// (or removed, when the source goes away). `NoopIndexer` is the default
/// until embeddings are wired in; kept behind a trait so that work can
/// plug in without touching the ingestion pipeline.
#[async_trait]
pub trait ChunkIndexer: Send + Sync {
    async fn index_source(&self, pool: &SqlitePool, source_id: &str) -> anyhow::Result<()>;
    async fn remove_source(&self, pool: &SqlitePool, source_id: &str) -> anyhow::Result<()>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoopIndexer;

#[async_trait]
impl ChunkIndexer for NoopIndexer {
    async fn index_source(&self, _pool: &SqlitePool, _source_id: &str) -> anyhow::Result<()> {
        Ok(())
    }

    async fn remove_source(&self, _pool: &SqlitePool, _source_id: &str) -> anyhow::Result<()> {
        Ok(())
    }
}

/// Maps a detected kind back to the extension used for the stored file
/// name, independent of whatever extension/case the client sent.
fn stored_extension(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Pdf => "pdf",
        SourceKind::Docx => "docx",
        SourceKind::Markdown => "md",
        SourceKind::Text => "txt",
        _ => "bin",
    }
}

/// Validates and stores an uploaded file as a new, `pending` source, then
/// kicks off ingestion in the background. The returned record reflects
/// the `pending` state right after creation; poll `GET /sources/{id}` (or
/// await `ingest_source` directly in tests) to see it move on.
pub async fn create_upload_source(
    state: &AppState,
    project_id: &str,
    filename: &str,
    bytes: &[u8],
) -> Result<SourceRecord, UploadError> {
    if bytes.len() > MAX_UPLOAD_BYTES {
        return Err(UploadError::TooLarge);
    }

    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let kind = SourceKind::from_extension(ext).ok_or(UploadError::UnsupportedKind)?;

    let title = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Unbenannt")
        .to_string();

    let record = sources::create(&state.pool, project_id, kind.as_str(), &title, None).await?;

    let rel_path = format!(
        "{project_id}/sources/{}.{}",
        record.id,
        stored_extension(kind)
    );
    let abs_path = state.files_dir.join(&rel_path);
    if let Some(parent) = abs_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&abs_path, bytes).await?;
    sources::set_file_path(&state.pool, &record.id, &rel_path).await?;

    spawn_ingest(state.clone(), record.id.clone());

    sources::get(&state.pool, &record.id)
        .await
        .map_err(UploadError::from)
}

/// German message recorded on a source that a crashed/restarted process
/// left behind in `pending`/`processing`, or whose ingest task panicked
/// outright: there is no earlier error to show, so this says why it
/// stopped instead of leaving the source stuck forever.
pub const INTERRUPTED_MESSAGE: &str = "Verarbeitung wurde unterbrochen. Bitte erneut versuchen.";

/// Spawns `ingest_source` on the background runtime. However it ends -
/// `Ok`, `Err`, or a panic - the source is guaranteed to leave `pending`/
/// `processing` behind: on `Err` it's marked `failed` with that error, and
/// a panic (caught so it can't take the runtime down) is treated the same
/// way, recorded as `INTERRUPTED_MESSAGE` since the panic message itself
/// isn't something a user should see.
pub fn spawn_ingest(state: AppState, source_id: String) {
    tokio::spawn(async move {
        let result = std::panic::AssertUnwindSafe(ingest_source(&state, &source_id))
            .catch_unwind()
            .await;
        let failure = match result {
            Ok(Ok(())) => None,
            Ok(Err(err)) => Some(err.to_string()),
            Err(_panic) => {
                tracing::error!(source_id, "ingest_source panicked");
                Some(INTERRUPTED_MESSAGE.to_string())
            }
        };
        if let Some(message) = failure {
            tracing::error!(error = %message, source_id, "ingest_source failed");
            if let Err(err) =
                sources::set_status(&state.pool, &source_id, "failed", Some(&message)).await
            {
                tracing::error!(error = %err, source_id, "failed to record ingest failure");
            }
        }
    });
}

/// Runs the full ingest pipeline for an already-stored source: extract,
/// chunk, replace its chunks, index, and record the resulting status.
/// Exposed separately from `spawn_ingest` so tests can await it and see
/// the final status deterministically. Leaves the source in `processing`
/// on `Err`; `spawn_ingest` (not this function) is what turns that into
/// `failed`, so callers awaiting this directly must do the same.
pub async fn ingest_source(state: &AppState, source_id: &str) -> anyhow::Result<()> {
    let source = sources::get(&state.pool, source_id).await?;
    let kind = SourceKind::from_db_str(&source.kind)
        .ok_or_else(|| anyhow::anyhow!("source {source_id} has unknown kind {}", source.kind))?;
    let Some(file_path) = source.file_path.as_ref() else {
        anyhow::bail!("source {source_id} has no stored file");
    };
    let abs_path = state.files_dir.join(file_path);

    sources::set_status(&state.pool, source_id, "processing", None).await?;

    let doc = match state.ingestor.extract(&abs_path, kind).await {
        Ok(doc) => doc,
        Err(err) => {
            sources::set_status(&state.pool, source_id, "failed", Some(&err.to_string())).await?;
            return Ok(());
        }
    };

    let drafts = chunk_document(&doc, ChunkOptions::default());
    if let Some(message) = chunk_limit_error(drafts.len(), MAX_CHUNKS_PER_SOURCE) {
        sources::set_status(&state.pool, source_id, "failed", Some(&message)).await?;
        return Ok(());
    }
    sources::replace_chunks(&state.pool, source_id, &drafts).await?;

    if let Some(ingestor_used) = doc.ingestor_used {
        let meta = json!({ "ingestor": ingestor_used }).to_string();
        sources::set_meta(&state.pool, source_id, &meta).await?;
    }

    if let Err(err) = state.indexer.index_source(&state.pool, source_id).await {
        tracing::warn!(error = %err, source_id, "chunk indexer failed");
    }

    sources::set_status(&state.pool, source_id, "ready", None).await?;
    Ok(())
}

/// Marks every source still `pending`/`processing` as `failed`. Meant to
/// run once at startup: those statuses only exist while a background
/// ingest task is in flight, so if one is seen when the process starts,
/// the previous run crashed or was killed mid-ingest and the task is
/// never coming back to finish it.
pub async fn fail_interrupted_sources(pool: &SqlitePool) -> anyhow::Result<u64> {
    let result = sqlx::query(
        "UPDATE sources SET status = 'failed', error = ?1 WHERE status IN ('pending', 'processing')",
    )
    .bind(INTERRUPTED_MESSAGE)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::db::{init_test_pool, projects};
    use crate::llm::{LlmProvider, MockProvider};
    use crate::state::ProviderFactory;
    use crate::tools::ToolRegistry;

    #[test]
    fn stored_extension_matches_detected_kind() {
        assert_eq!(stored_extension(SourceKind::Pdf), "pdf");
        assert_eq!(stored_extension(SourceKind::Docx), "docx");
        assert_eq!(stored_extension(SourceKind::Markdown), "md");
        assert_eq!(stored_extension(SourceKind::Text), "txt");
    }

    /// Always panics, so `index_source` stands in for whatever real bug
    /// (or future change) might make a step of `ingest_source` panic
    /// instead of returning an `Err`.
    #[derive(Debug, Default, Clone, Copy)]
    struct PanickingIndexer;

    #[async_trait]
    impl ChunkIndexer for PanickingIndexer {
        async fn index_source(&self, _pool: &SqlitePool, _source_id: &str) -> anyhow::Result<()> {
            panic!("boom: simulated indexer panic");
        }

        async fn remove_source(&self, _pool: &SqlitePool, _source_id: &str) -> anyhow::Result<()> {
            Ok(())
        }
    }

    async fn test_state(pool: SqlitePool, indexer: Arc<dyn ChunkIndexer>) -> AppState {
        let mock = Arc::new(MockProvider::new());
        let provider_factory: ProviderFactory =
            Arc::new(move |_record| mock.clone() as Arc<dyn LlmProvider>);
        AppState {
            pool,
            token: None,
            provider_factory,
            http_client: reqwest::Client::new(),
            cors_origins: Vec::new(),
            ingestor: Arc::new(crate::sources::FallbackIngestor),
            indexer,
            files_dir: std::env::temp_dir(),
            embedder: None,
            reranker: None,
            search_override: None,
            literature_override: None,
            zotero_override: None,
            recipe_fetch_override: None,
            tools: Arc::new(ToolRegistry::builtin()),
            running_turns: Arc::new(Mutex::new(HashMap::new())),
            vector_sync_running: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            renderer: Arc::new(crate::docs::typst::LocalTypstRenderer),
            latex: Arc::new(crate::docs::latex::TectonicEngine::new(
                None,
                std::env::temp_dir(),
                std::env::temp_dir(),
            )),
            office: Arc::new(crate::docs::office::OfficeCliEngine::new(
                None,
                std::env::temp_dir(),
            )),
            laws: Arc::new(crate::legal::GiiLawProvider::default()),
            cases: Arc::new(crate::legal::OpenLegalDataProvider::default()),
        }
    }

    /// Returns `Err` from `index_source` without panicking, standing in
    /// for an embedding service that is unreachable or erroring.
    /// `VectorIndexer` itself already turns that into `Ok(())` (see
    /// `retrieval::indexer`'s own tests), but this guards the
    /// `ingest_source` level too: even a raw `Err` from whatever
    /// `ChunkIndexer` is configured must never leave the source `failed`
    /// - full-text search must still work off whatever got chunked.
    #[derive(Debug, Default, Clone, Copy)]
    struct FailingIndexer;

    #[async_trait]
    impl ChunkIndexer for FailingIndexer {
        async fn index_source(&self, _pool: &SqlitePool, _source_id: &str) -> anyhow::Result<()> {
            anyhow::bail!("embedding service unreachable")
        }

        async fn remove_source(&self, _pool: &SqlitePool, _source_id: &str) -> anyhow::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_failing_indexer_still_leaves_the_source_ready() {
        let pool = init_test_pool().await;
        let project = projects::create(&pool, "p", "research", None, None, None)
            .await
            .unwrap();
        let source = sources::create(&pool, &project.id, "text", "note", None)
            .await
            .unwrap();
        sources::set_file_path(&pool, &source.id, "note.txt")
            .await
            .unwrap();
        let state = test_state(pool.clone(), Arc::new(FailingIndexer)).await;
        tokio::fs::write(state.files_dir.join("note.txt"), "ein kurzer text")
            .await
            .unwrap();

        ingest_source(&state, &source.id).await.unwrap();

        let record = sources::get(&pool, &source.id).await.unwrap();
        assert_eq!(record.status, "ready");
    }

    /// `ingest_source` returning `Err` (here: a source whose `file_path`
    /// was never set) must still leave the source `failed` with that
    /// error, not stuck in `processing` forever.
    #[tokio::test]
    async fn spawn_ingest_marks_source_failed_on_error() {
        let pool = init_test_pool().await;
        let project = projects::create(&pool, "p", "research", None, None, None)
            .await
            .unwrap();
        let source = sources::create(&pool, &project.id, "text", "No file", None)
            .await
            .unwrap();
        let state = test_state(pool.clone(), Arc::new(NoopIndexer)).await;

        spawn_ingest(state.clone(), source.id.clone());

        for _ in 0..200 {
            let record = sources::get(&pool, &source.id).await.unwrap();
            if record.status == "failed" {
                assert!(record.error.unwrap().contains("has no stored file"));
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("source never reached failed status");
    }

    /// A panic anywhere inside `ingest_source` must be caught and turned
    /// into a `failed` status with `INTERRUPTED_MESSAGE`, instead of
    /// taking the whole background task down silently and leaving the
    /// source in `processing` forever.
    #[tokio::test]
    async fn spawn_ingest_marks_source_failed_on_panic() {
        let pool = init_test_pool().await;
        let project = projects::create(&pool, "p", "research", None, None, None)
            .await
            .unwrap();
        let source = sources::create(&pool, &project.id, "text", "note", None)
            .await
            .unwrap();
        sources::set_file_path(&pool, &source.id, "irrelevant.txt")
            .await
            .unwrap();
        let state = test_state(pool.clone(), Arc::new(PanickingIndexer)).await;
        let abs_path = state.files_dir.join("irrelevant.txt");
        tokio::fs::write(&abs_path, b"hello").await.unwrap();

        spawn_ingest(state.clone(), source.id.clone());

        for _ in 0..200 {
            let record = sources::get(&pool, &source.id).await.unwrap();
            if record.status == "failed" {
                assert_eq!(record.error.as_deref(), Some(INTERRUPTED_MESSAGE));
                let _ = tokio::fs::remove_file(&abs_path).await;
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let _ = tokio::fs::remove_file(&abs_path).await;
        panic!("source never reached failed status");
    }

    #[tokio::test]
    async fn fail_interrupted_sources_only_touches_pending_and_processing() {
        let pool = init_test_pool().await;
        let project = projects::create(&pool, "p", "research", None, None, None)
            .await
            .unwrap();
        let pending = sources::create(&pool, &project.id, "text", "Pending", None)
            .await
            .unwrap();
        let ready = sources::create(&pool, &project.id, "text", "Ready", None)
            .await
            .unwrap();
        sources::set_status(&pool, &ready.id, "ready", None)
            .await
            .unwrap();

        let affected = fail_interrupted_sources(&pool).await.unwrap();
        assert_eq!(affected, 1);

        let pending = sources::get(&pool, &pending.id).await.unwrap();
        assert_eq!(pending.status, "failed");
        assert_eq!(pending.error.as_deref(), Some(INTERRUPTED_MESSAGE));

        let ready = sources::get(&pool, &ready.id).await.unwrap();
        assert_eq!(ready.status, "ready");
    }

    #[test]
    fn chunk_limit_error_is_none_within_bounds_and_some_over_it() {
        assert!(chunk_limit_error(5, 5).is_none());
        assert_eq!(
            chunk_limit_error(6, 5).unwrap(),
            "Die Quelle ist zu groß (mehr als 5 Abschnitte)."
        );
    }

    /// A document whose chunk count exceeds the real [`MAX_CHUNKS_PER_SOURCE`]
    /// must fail ingest outright with the German over-limit message instead
    /// of indexing a partial/truncated set of chunks.
    #[tokio::test]
    async fn ingest_source_fails_a_document_with_too_many_chunks() {
        let pool = init_test_pool().await;
        let project = projects::create(&pool, "p", "research", None, None, None)
            .await
            .unwrap();
        let source = sources::create(&pool, &project.id, "text", "Riesig", None)
            .await
            .unwrap();
        sources::set_file_path(&pool, &source.id, "huge.txt")
            .await
            .unwrap();
        let state = test_state(pool.clone(), Arc::new(NoopIndexer)).await;
        let abs_path = state.files_dir.join("huge.txt");
        // One paragraph per target-sized chunk, well past the limit.
        let paragraph = "wort ".repeat(240); // ~1200 chars
        let huge_text = std::iter::repeat_n(paragraph, MAX_CHUNKS_PER_SOURCE + 50)
            .collect::<Vec<_>>()
            .join("\n\n");
        tokio::fs::write(&abs_path, huge_text).await.unwrap();

        ingest_source(&state, &source.id).await.unwrap();

        let record = sources::get(&pool, &source.id).await.unwrap();
        assert_eq!(record.status, "failed");
        assert_eq!(
            record.error.as_deref(),
            Some("Die Quelle ist zu groß (mehr als 3000 Abschnitte).")
        );
        let _ = tokio::fs::remove_file(&abs_path).await;
    }
}
