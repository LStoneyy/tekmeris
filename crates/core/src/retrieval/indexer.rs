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
        match self.embedder.prepare().await {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            Err(err) => {
                // The embedding service isn't reachable right now. Leave
                // this source's vectors as they are (none, on first
                // ingest) and let full-text search carry it; a later
                // manual/automatic reindex can fill vectors in once the
                // service is back.
                tracing::warn!(
                    error = %err,
                    source_id,
                    "embedder not reachable, skipping vector indexing for this source"
                );
                return Ok(());
            }
        }

        vector::ensure_index_for_embedder(pool, self.embedder.as_ref()).await?;
        vector::delete_orphan_vectors(pool).await?;

        let rows = chunk_rows_for_source(pool, source_id).await?;
        if rows.is_empty() {
            // Nothing to embed, and (per `delete_orphan_vectors` above)
            // this source has no rowid left for a stale vector to point
            // at either.
            return Ok(());
        }

        // Embed everything first, and only touch the vector table once
        // every batch has actually succeeded: deleting the old vectors
        // up front (as this used to do) would leave a source with no
        // vectors at all the moment any batch failed, even though its
        // previous vectors were still perfectly usable for search.
        let rowids: Vec<i64> = rows.iter().map(|(rowid, _)| *rowid).collect();
        let texts: Vec<String> = rows.iter().map(|(_, text)| text.clone()).collect();
        let mut vectors = Vec::with_capacity(texts.len());
        for batch in texts.chunks(EMBED_BATCH_SIZE) {
            match self.embedder.embed_passages(batch.to_vec()).await {
                Ok(embedded) => vectors.extend(embedded),
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        source_id,
                        "embedding batch failed, leaving this source's existing vectors untouched"
                    );
                    return Ok(());
                }
            }
        }

        vector::delete_vectors(pool, &rowids).await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{init_test_pool, projects, sources};
    use crate::sources::chunking::ChunkDraft;

    /// `prepare()` fails as if the embedding service were unreachable.
    struct FailingPrepareEmbedder;

    #[async_trait]
    impl Embedder for FailingPrepareEmbedder {
        fn id(&self) -> String {
            "failing-prepare".to_string()
        }

        fn dim(&self) -> usize {
            8
        }

        async fn embed_passages(&self, texts: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>> {
            Ok(texts.iter().map(|_| vec![0.0; 8]).collect())
        }

        async fn embed_query(&self, _text: &str) -> anyhow::Result<Vec<f32>> {
            Ok(vec![0.0; 8])
        }

        async fn prepare(&self) -> anyhow::Result<bool> {
            anyhow::bail!("embedding service unreachable")
        }
    }

    /// `prepare()` reports "not configured", same as `RemoteEmbedder`
    /// with `embedding.mode` set to `off` or no model/base URL set.
    struct UnconfiguredEmbedder;

    #[async_trait]
    impl Embedder for UnconfiguredEmbedder {
        fn id(&self) -> String {
            "unconfigured".to_string()
        }

        fn dim(&self) -> usize {
            0
        }

        async fn embed_passages(&self, _texts: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>> {
            anyhow::bail!("not configured")
        }

        async fn embed_query(&self, _text: &str) -> anyhow::Result<Vec<f32>> {
            anyhow::bail!("not configured")
        }

        async fn prepare(&self) -> anyhow::Result<bool> {
            Ok(false)
        }
    }

    /// `prepare()` succeeds, but every embedding call fails - standing in
    /// for a service that answers health checks but errors on the actual
    /// embedding request.
    struct FailingEmbedEmbedder;

    #[async_trait]
    impl Embedder for FailingEmbedEmbedder {
        fn id(&self) -> String {
            "failing-embed".to_string()
        }

        fn dim(&self) -> usize {
            8
        }

        async fn embed_passages(&self, _texts: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>> {
            anyhow::bail!("embedding request failed")
        }

        async fn embed_query(&self, _text: &str) -> anyhow::Result<Vec<f32>> {
            anyhow::bail!("embedding request failed")
        }
    }

    /// Same `id()`/`dim()` as [`FailingEmbedEmbedder`] (so re-indexing with
    /// it never rebuilds the vector table out from under the follow-up
    /// failing run), but actually embeds successfully - used to seed a
    /// source with real vectors before the failure case runs.
    struct WorkingEmbedder;

    #[async_trait]
    impl Embedder for WorkingEmbedder {
        fn id(&self) -> String {
            "failing-embed".to_string()
        }

        fn dim(&self) -> usize {
            8
        }

        async fn embed_passages(&self, texts: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>> {
            Ok(texts.iter().map(|_| vec![1.0; 8]).collect())
        }

        async fn embed_query(&self, _text: &str) -> anyhow::Result<Vec<f32>> {
            Ok(vec![1.0; 8])
        }
    }

    async fn source_with_one_chunk(pool: &SqlitePool) -> String {
        let project = projects::create(pool, "p", "research", None, None, None)
            .await
            .unwrap();
        let source = sources::create(pool, &project.id, "text", "note", None)
            .await
            .unwrap();
        sources::replace_chunks(
            pool,
            &source.id,
            &[ChunkDraft {
                ordinal: 0,
                text: "ein kurzer text".to_string(),
                page_from: None,
                page_to: None,
                section: None,
                token_count: 3,
            }],
        )
        .await
        .unwrap();
        source.id
    }

    #[tokio::test]
    async fn index_source_is_ok_and_writes_no_vectors_when_the_service_is_unreachable() {
        crate::retrieval::vector::ensure_vec_extension_registered();
        let pool = init_test_pool().await;
        let source_id = source_with_one_chunk(&pool).await;
        let indexer = VectorIndexer::new(Arc::new(FailingPrepareEmbedder));

        indexer.index_source(&pool, &source_id).await.unwrap();

        assert_eq!(vector::vector_count(&pool).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn index_source_is_ok_and_writes_no_vectors_when_not_configured() {
        crate::retrieval::vector::ensure_vec_extension_registered();
        let pool = init_test_pool().await;
        let source_id = source_with_one_chunk(&pool).await;
        let indexer = VectorIndexer::new(Arc::new(UnconfiguredEmbedder));

        indexer.index_source(&pool, &source_id).await.unwrap();

        assert_eq!(vector::vector_count(&pool).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn index_source_is_ok_and_writes_no_vectors_when_embedding_fails() {
        crate::retrieval::vector::ensure_vec_extension_registered();
        let pool = init_test_pool().await;
        let source_id = source_with_one_chunk(&pool).await;
        let indexer = VectorIndexer::new(Arc::new(FailingEmbedEmbedder));

        indexer.index_source(&pool, &source_id).await.unwrap();

        assert_eq!(vector::vector_count(&pool).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn index_source_leaves_existing_vectors_untouched_when_embedding_fails() {
        crate::retrieval::vector::ensure_vec_extension_registered();
        let pool = init_test_pool().await;
        let source_id = source_with_one_chunk(&pool).await;

        let working = VectorIndexer::new(Arc::new(WorkingEmbedder));
        working.index_source(&pool, &source_id).await.unwrap();
        assert_eq!(vector::vector_count(&pool).await.unwrap(), 1);

        let failing = VectorIndexer::new(Arc::new(FailingEmbedEmbedder));
        failing.index_source(&pool, &source_id).await.unwrap();

        assert_eq!(
            vector::vector_count(&pool).await.unwrap(),
            1,
            "a failed re-embed must not delete the vectors that were already there"
        );
    }
}
