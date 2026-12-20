use std::sync::Arc;

use async_trait::async_trait;
use sqlx::{Row, SqlitePool};

use super::embed::Embedder;
use super::vector;
use crate::sources::service::ChunkIndexer;

const EMBED_BATCH_SIZE: usize = 32;

/// `ChunkIndexer` backed by a real embedder: keeps `chunks_vec` in sync
/// with whatever a source's current chunks are.
pub struct VectorIndexer {
    pub embedder: Arc<dyn Embedder>,
}

impl VectorIndexer {
    pub fn new(embedder: Arc<dyn Embedder>) -> Self {
        Self { embedder }
    }
}

async fn chunk_rows_for_source(
    pool: &SqlitePool,
    source_id: &str,
) -> anyhow::Result<Vec<(i64, String)>> {
    let rows =
        sqlx::query("SELECT rowid, text FROM chunks WHERE source_id = ?1 ORDER BY ordinal ASC")
            .bind(source_id)
            .fetch_all(pool)
            .await?;
    rows.into_iter()
        .map(|r| {
            let rowid: i64 = r.try_get(0)?;
            let text: String = r.try_get(1)?;
            Ok((rowid, text))
        })
        .collect()
}

#[async_trait]
impl ChunkIndexer for VectorIndexer {
    async fn index_source(&self, pool: &SqlitePool, source_id: &str) -> anyhow::Result<()> {
        vector::ensure_index_for_embedder(pool, self.embedder.as_ref()).await?;
        vector::delete_orphan_vectors(pool).await?;

        let rows = chunk_rows_for_source(pool, source_id).await?;
        let rowids: Vec<i64> = rows.iter().map(|(rowid, _)| *rowid).collect();
        vector::delete_vectors(pool, &rowids).await?;
        if rows.is_empty() {
            return Ok(());
        }

        let texts: Vec<String> = rows.iter().map(|(_, text)| text.clone()).collect();
        let mut vectors = Vec::with_capacity(texts.len());
        for batch in texts.chunks(EMBED_BATCH_SIZE) {
            let embedded = self.embedder.embed_passages(batch.to_vec()).await?;
            vectors.extend(embedded);
        }

        let pairs: Vec<(i64, Vec<f32>)> = rowids.into_iter().zip(vectors).collect();
        vector::upsert_vectors(pool, &pairs).await?;
        Ok(())
    }

    async fn remove_source(&self, pool: &SqlitePool, source_id: &str) -> anyhow::Result<()> {
        let rows = chunk_rows_for_source(pool, source_id).await?;
        let rowids: Vec<i64> = rows.into_iter().map(|(rowid, _)| rowid).collect();
        vector::delete_vectors(pool, &rowids).await?;
        Ok(())
    }
}

/// Re-embeds every `ready` source, in whatever project. Used after a
/// dimension/model change rebuilt the vector table, and by the manual
/// `/api/retrieval/reindex` endpoint.
pub async fn reindex_all_ready_sources(
    pool: &SqlitePool,
    indexer: &dyn ChunkIndexer,
) -> anyhow::Result<()> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM sources WHERE status = 'ready'")
        .fetch_all(pool)
        .await?;
    for id in ids {
        if let Err(err) = indexer.index_source(pool, &id).await {
            tracing::warn!(error = %err, source_id = %id, "reindex failed for source");
        }
    }
    Ok(())
}
