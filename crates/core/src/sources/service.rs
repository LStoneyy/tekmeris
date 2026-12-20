use std::path::Path;

use async_trait::async_trait;
use serde_json::json;
use sqlx::SqlitePool;

use super::chunking::{chunk_document, ChunkOptions};
use super::ingest::SourceKind;
use crate::db::sources::{self, SourceRecord};
use crate::state::AppState;

/// Hard ceiling on an uploaded file's size.
pub const MAX_UPLOAD_BYTES: usize = 100 * 1024 * 1024;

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

/// Spawns `ingest_source` on the background runtime, logging (but not
/// propagating) any error so a slow or failing ingest never blocks or
/// crashes the request that created the source.
pub fn spawn_ingest(state: AppState, source_id: String) {
    tokio::spawn(async move {
        if let Err(err) = ingest_source(&state, &source_id).await {
            tracing::error!(error = %err, source_id, "ingest_source failed");
        }
    });
}

/// Runs the full ingest pipeline for an already-stored source: extract,
/// chunk, replace its chunks, index, and record the resulting status.
/// Exposed separately from `spawn_ingest` so tests can await it and see
/// the final status deterministically.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_extension_matches_detected_kind() {
        assert_eq!(stored_extension(SourceKind::Pdf), "pdf");
        assert_eq!(stored_extension(SourceKind::Docx), "docx");
        assert_eq!(stored_extension(SourceKind::Markdown), "md");
        assert_eq!(stored_extension(SourceKind::Text), "txt");
    }
}
