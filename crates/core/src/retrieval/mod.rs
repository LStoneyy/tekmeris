pub mod embed;
pub mod indexer;
pub mod mock;
pub mod reference_list;
pub mod remote;
pub mod search;
pub mod vector;

#[cfg(feature = "local-embeddings")]
pub mod fastembed;
#[cfg(feature = "local-embeddings")]
pub mod model_store;

pub use embed::{Embedder, Reranker};
pub use indexer::{reindex_all_ready_sources, VectorIndexer};
pub use reference_list::{looks_like_glossary, looks_like_reference_list};
pub use remote::RemoteEmbedder;
pub use search::{hybrid_search, ChunkInfo, SearchHit, SearchParams, SourceInfo};

use crate::state::AppState;

/// Makes sure the vector table matches whatever embedder `state` is
/// currently holding, re-embedding every `ready` source when that
/// required rebuilding it. This is the only place that creates/rebuilds
/// the table outside of a direct, explicit reindex request - `hybrid_search`
/// itself only ever reads it (see [`vector::index_matches_embedder`]).
///
/// Run once at startup (right after the embedder/reranker warm-up) and
/// again, in the background, whenever an `embedding.*` setting is
/// written. Does nothing when no embedder is configured at all, and
/// skips the run entirely (logging instead of blocking) if another sync
/// is already in progress, guarded by `state.vector_sync_running`.
pub async fn sync_vector_index(state: &AppState) {
    let Some(embedder) = &state.embedder else {
        return;
    };
    if state
        .vector_sync_running
        .swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        tracing::info!("vector index sync already running, skipping this request");
        return;
    }
    struct RunningGuard<'a>(&'a std::sync::atomic::AtomicBool);
    impl Drop for RunningGuard<'_> {
        fn drop(&mut self) {
            self.0.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let _guard = RunningGuard(&state.vector_sync_running);

    match embedder.prepare().await {
        Ok(true) => {
            if let Err(err) = embedder.embed_query("warm up").await {
                tracing::warn!(error = %err, "embedder warm-up failed");
            }
            match vector::ensure_index_for_embedder(&state.pool, embedder.as_ref()).await {
                Ok(true) => {
                    if let Err(err) =
                        reindex_all_ready_sources(&state.pool, state.indexer.as_ref()).await
                    {
                        tracing::error!(error = %err, "background reindex after model change failed");
                    }
                }
                Ok(false) => {}
                Err(err) => {
                    tracing::warn!(error = %err, "failed to ensure the vector index")
                }
            }
        }
        Ok(false) => {
            tracing::info!("embedding is not configured; search runs full-text-only until it is")
        }
        Err(err) => tracing::warn!(
            error = %err,
            "embedder not reachable; search runs full-text-only until it is"
        ),
    }
}
