//! sqlite-vec integration: registering the extension, creating/recreating
//! the vector table for whatever embedder is active, and the raw
//! insert/delete/KNN operations the indexer and search use.

use std::sync::Once;

use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};

use super::embed::Embedder;

static VEC_INIT: Once = Once::new();

/// Registers the sqlite-vec extension process-wide via
/// `sqlite3_auto_extension`, so every connection sqlx opens afterwards
/// (including the pool's very first one) has `vec0`/`vec_version()`
/// available. Must run before `db::init_pool` opens the pool. Guarded by
/// `Once` because SQLite would otherwise register the extension again on
/// every call, which it does not need and warns about.
pub fn ensure_vec_extension_registered() {
    VEC_INIT.call_once(|| unsafe {
        type VecInitFn = unsafe extern "C" fn(
            *mut libsqlite3_sys::sqlite3,
            *mut *mut std::os::raw::c_char,
            *const libsqlite3_sys::sqlite3_api_routines,
        ) -> std::os::raw::c_int;
        libsqlite3_sys::sqlite3_auto_extension(Some(std::mem::transmute::<*const (), VecInitFn>(
            sqlite_vec::sqlite3_vec_init as *const (),
        )));
    });
}

/// What the vector index was last built for, persisted under the
/// `embedding.index` settings key so a restart with a different model
/// (or a different dimension of the same model) is detected.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexDescriptor {
    pub model: String,
    pub dim: usize,
}

const SETTINGS_KEY: &str = "embedding.index";
const VEC_TABLE: &str = "chunks_vec";

async fn read_descriptor(pool: &SqlitePool) -> anyhow::Result<Option<IndexDescriptor>> {
    let all = crate::db::settings::get_all(pool).await?;
    Ok(all
        .get(SETTINGS_KEY)
        .and_then(|v| serde_json::from_value(v.clone()).ok()))
}

async fn write_descriptor(pool: &SqlitePool, descriptor: &IndexDescriptor) -> anyhow::Result<()> {
    crate::db::settings::set(pool, SETTINGS_KEY, &serde_json::to_value(descriptor)?).await?;
    Ok(())
}

async fn create_table(pool: &SqlitePool, dim: usize) -> anyhow::Result<()> {
    // Dynamic only in the table name constant and the dimension (an
    // integer we computed, never user input), so asserting this is safe
    // to run as-is is correct, not a workaround.
    let sql = format!(
        "CREATE VIRTUAL TABLE IF NOT EXISTS {VEC_TABLE} USING vec0(\
            chunk_rowid INTEGER PRIMARY KEY, \
            embedding float[{dim}] distance_metric=cosine)"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?;
    Ok(())
}

async fn drop_table(pool: &SqlitePool) -> anyhow::Result<()> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP TABLE IF EXISTS {VEC_TABLE}"
    )))
    .execute(pool)
    .await?;
    Ok(())
}

/// Makes sure the vector table matches `embedder`'s model/dimension,
/// (re)creating it if this is the first run or the active embedder
/// changed. Returns `true` when the table was (re)created, meaning any
/// previously indexed vectors are gone and sources need re-embedding.
pub async fn ensure_index_for_embedder(
    pool: &SqlitePool,
    embedder: &dyn Embedder,
) -> anyhow::Result<bool> {
    let wanted = IndexDescriptor {
        model: embedder.id(),
        dim: embedder.dim(),
    };
    let current = read_descriptor(pool).await?;
    if current.as_ref() == Some(&wanted) {
        create_table(pool, wanted.dim).await?;
        return Ok(false);
    }
    drop_table(pool).await?;
    create_table(pool, wanted.dim).await?;
    write_descriptor(pool, &wanted).await?;
    Ok(true)
}

/// Read-only check for whether the vector table already matches
/// `embedder`'s model/dimension and actually exists. Unlike
/// [`ensure_index_for_embedder`], this never creates, drops or otherwise
/// writes to the table - for callers (namely `hybrid_search`) that must
/// never rebuild the index themselves, only decide whether to use it as
/// is or skip the vector half of a search for now.
pub async fn index_matches_embedder(
    pool: &SqlitePool,
    embedder: &dyn Embedder,
) -> anyhow::Result<bool> {
    let wanted = IndexDescriptor {
        model: embedder.id(),
        dim: embedder.dim(),
    };
    let current = read_descriptor(pool).await?;
    if current.as_ref() != Some(&wanted) {
        return Ok(false);
    }
    table_exists(pool).await
}

fn embedding_to_json(vector: &[f32]) -> String {
    serde_json::to_string(vector).expect("floats always serialise")
}

/// Inserts/replaces the embeddings for `rows` (`chunk_rowid`, vector).
pub async fn upsert_vectors(pool: &SqlitePool, rows: &[(i64, Vec<f32>)]) -> anyhow::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    for (rowid, vector) in rows {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT OR REPLACE INTO {VEC_TABLE} (chunk_rowid, embedding) VALUES (?1, ?2)"
        )))
        .bind(rowid)
        .bind(embedding_to_json(vector))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Deletes the vectors for exactly these chunk rowids, if present.
pub async fn delete_vectors(pool: &SqlitePool, rowids: &[i64]) -> anyhow::Result<()> {
    if rowids.is_empty() {
        return Ok(());
    }
    // No vector table yet (no embedding has ever been written): nothing
    // to delete.
    if !table_exists(pool).await? {
        return Ok(());
    }
    let mut qb = sqlx::QueryBuilder::new(format!("DELETE FROM {VEC_TABLE} WHERE chunk_rowid IN ("));
    let mut sep = qb.separated(", ");
    for rowid in rowids {
        sep.push_bind(rowid);
    }
    qb.push(")");
    qb.build().execute(pool).await?;
    Ok(())
}

/// Removes vector rows whose `chunk_rowid` no longer has a matching
/// `chunks` row. A re-ingest deletes and reinserts a source's chunks
/// before the indexer runs, so old vectors can be left pointing at a
/// rowid SQLite may since have reused for an unrelated chunk; sweeping
/// orphans before writing new vectors keeps that from ever colliding or
/// leaking a stale hit.
pub async fn delete_orphan_vectors(pool: &SqlitePool) -> anyhow::Result<()> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM {VEC_TABLE} WHERE chunk_rowid NOT IN (SELECT rowid FROM chunks)"
    )))
    .execute(pool)
    .await
    .ok();
    Ok(())
}

/// Nearest-neighbour search: returns up to `k` `(chunk_rowid, distance)`
/// pairs ordered by ascending distance (closest first). Returns an empty
/// vec rather than erroring when the vector table does not exist yet
/// (nothing has been indexed).
pub async fn knn_search(
    pool: &SqlitePool,
    query: &[f32],
    k: usize,
) -> anyhow::Result<Vec<(i64, f64)>> {
    let sql = format!(
        "SELECT chunk_rowid, distance FROM {VEC_TABLE} WHERE embedding MATCH ?1 AND k = ?2 ORDER BY distance"
    );
    let result = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(embedding_to_json(query))
        .bind(k as i64)
        .fetch_all(pool)
        .await;
    let rows = match result {
        Ok(rows) => rows,
        Err(_) => return Ok(Vec::new()),
    };
    rows.into_iter()
        .map(|r| {
            let rowid: i64 = r.try_get("chunk_rowid")?;
            let distance: f64 = r.try_get("distance")?;
            Ok((rowid, distance))
        })
        .collect()
}

async fn table_exists(pool: &SqlitePool) -> anyhow::Result<bool> {
    let found: Option<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE name = ?1")
            .bind(VEC_TABLE)
            .fetch_optional(pool)
            .await?;
    Ok(found.is_some())
}

/// Total number of vectors currently indexed, 0 if the table is absent.
pub async fn vector_count(pool: &SqlitePool) -> anyhow::Result<i64> {
    let result: Result<i64, sqlx::Error> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM {VEC_TABLE}"
    )))
    .fetch_one(pool)
    .await;
    Ok(result.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn deleting_vectors_without_a_vector_table_is_a_no_op() {
        ensure_vec_extension_registered();
        let pool = crate::db::init_test_pool().await;
        delete_vectors(&pool, &[1, 2, 3]).await.unwrap();
    }
    use crate::db::init_test_pool;
    use crate::retrieval::mock::HashEmbedder;

    #[tokio::test]
    async fn extension_loads_through_the_sqlx_pool() {
        ensure_vec_extension_registered();
        let pool = init_test_pool().await;
        let version: String = sqlx::query_scalar("SELECT vec_version()")
            .fetch_one(&pool)
            .await
            .expect("vec_version() should be callable");
        assert!(version.starts_with('v'));
    }

    #[tokio::test]
    async fn ensure_index_creates_once_and_rebuilds_on_dimension_change() {
        ensure_vec_extension_registered();
        let pool = init_test_pool().await;
        let small = HashEmbedder::new(8);

        let rebuilt = ensure_index_for_embedder(&pool, &small).await.unwrap();
        assert!(rebuilt, "first call should create the table");

        let rebuilt_again = ensure_index_for_embedder(&pool, &small).await.unwrap();
        assert!(!rebuilt_again, "same embedder should not rebuild");

        upsert_vectors(&pool, &[(1, vec![0.0; 8])]).await.unwrap();
        assert_eq!(vector_count(&pool).await.unwrap(), 1);

        let bigger = HashEmbedder::new(16);
        let rebuilt_for_new_dim = ensure_index_for_embedder(&pool, &bigger).await.unwrap();
        assert!(rebuilt_for_new_dim, "dimension change should rebuild");
        assert_eq!(
            vector_count(&pool).await.unwrap(),
            0,
            "rebuild drops old vectors"
        );
    }

    #[tokio::test]
    async fn index_matches_embedder_is_read_only_and_reflects_the_current_table() {
        ensure_vec_extension_registered();
        let pool = init_test_pool().await;
        let embedder = HashEmbedder::new(8);

        assert!(
            !index_matches_embedder(&pool, &embedder).await.unwrap(),
            "no table yet"
        );

        ensure_index_for_embedder(&pool, &embedder).await.unwrap();
        assert!(index_matches_embedder(&pool, &embedder).await.unwrap());

        let other = HashEmbedder::new(16);
        assert!(
            !index_matches_embedder(&pool, &other).await.unwrap(),
            "different model/dim must not match"
        );
        // Checking must not have touched the table built for `embedder`.
        assert!(index_matches_embedder(&pool, &embedder).await.unwrap());
    }

    #[tokio::test]
    async fn knn_search_orders_by_distance() {
        ensure_vec_extension_registered();
        let pool = init_test_pool().await;
        let embedder = HashEmbedder::new(8);
        ensure_index_for_embedder(&pool, &embedder).await.unwrap();

        upsert_vectors(
            &pool,
            &[
                (1, vec![1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
                (2, vec![0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            ],
        )
        .await
        .unwrap();

        let hits = knn_search(&pool, &[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 2)
            .await
            .unwrap();
        assert_eq!(hits[0].0, 1);
    }
}
