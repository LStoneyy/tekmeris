use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use super::{new_id, now_rfc3339, DbError, DbResult};
use crate::sources::chunking::ChunkDraft;

#[derive(Debug, Clone)]
pub struct SourceRecord {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub title: String,
    pub authors: Option<String>,
    pub year: Option<i64>,
    pub doi: Option<String>,
    pub url: Option<String>,
    pub zotero_key: Option<String>,
    pub citekey: Option<String>,
    pub file_path: Option<String>,
    pub fetched_at: Option<String>,
    pub meta: Option<String>,
    pub status: String,
    pub error: Option<String>,
    pub created_at: String,
}

fn from_row(row: SqliteRow) -> Result<SourceRecord, sqlx::Error> {
    Ok(SourceRecord {
        id: row.try_get("id")?,
        project_id: row.try_get("project_id")?,
        kind: row.try_get("kind")?,
        title: row.try_get("title")?,
        authors: row.try_get("authors")?,
        year: row.try_get("year")?,
        doi: row.try_get("doi")?,
        url: row.try_get("url")?,
        zotero_key: row.try_get("zotero_key")?,
        citekey: row.try_get("citekey")?,
        file_path: row.try_get("file_path")?,
        fetched_at: row.try_get("fetched_at")?,
        meta: row.try_get("meta")?,
        status: row.try_get("status")?,
        error: row.try_get("error")?,
        created_at: row.try_get("created_at")?,
    })
}

#[derive(Debug, Default)]
pub struct SourcePatch {
    pub title: Option<String>,
    pub authors: Option<Option<String>>,
    pub year: Option<Option<i64>>,
    pub doi: Option<Option<String>>,
    pub url: Option<Option<String>>,
    pub citekey: Option<Option<String>>,
}

#[allow(clippy::too_many_arguments)]
pub async fn create(
    pool: &SqlitePool,
    project_id: &str,
    kind: &str,
    title: &str,
    file_path: Option<&str>,
) -> DbResult<SourceRecord> {
    let id = new_id();
    let created_at = now_rfc3339();
    sqlx::query(
        "INSERT INTO sources (id, project_id, kind, title, file_path, status, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6)",
    )
    .bind(&id)
    .bind(project_id)
    .bind(kind)
    .bind(title)
    .bind(file_path)
    .bind(&created_at)
    .execute(pool)
    .await?;
    get(pool, &id).await
}

pub async fn get(pool: &SqlitePool, id: &str) -> DbResult<SourceRecord> {
    let row = sqlx::query("SELECT * FROM sources WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or(DbError::NotFound)?;
    Ok(from_row(row)?)
}

pub async fn list_for_project(pool: &SqlitePool, project_id: &str) -> DbResult<Vec<SourceRecord>> {
    let rows = sqlx::query("SELECT * FROM sources WHERE project_id = ?1 ORDER BY created_at DESC")
        .bind(project_id)
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|r| from_row(r).map_err(DbError::from))
        .collect()
}

pub async fn update(pool: &SqlitePool, id: &str, patch: SourcePatch) -> DbResult<SourceRecord> {
    let current = get(pool, id).await?;
    let title = patch.title.unwrap_or(current.title);
    let authors = patch.authors.unwrap_or(current.authors);
    let year = patch.year.unwrap_or(current.year);
    let doi = patch.doi.unwrap_or(current.doi);
    let url = patch.url.unwrap_or(current.url);
    let citekey = patch.citekey.unwrap_or(current.citekey);
    sqlx::query(
        "UPDATE sources SET title = ?1, authors = ?2, year = ?3, doi = ?4, url = ?5, citekey = ?6 WHERE id = ?7",
    )
    .bind(title)
    .bind(authors)
    .bind(year)
    .bind(doi)
    .bind(url)
    .bind(citekey)
    .bind(id)
    .execute(pool)
    .await?;
    get(pool, id).await
}

pub async fn set_status(
    pool: &SqlitePool,
    id: &str,
    status: &str,
    error: Option<&str>,
) -> DbResult<()> {
    sqlx::query("UPDATE sources SET status = ?1, error = ?2 WHERE id = ?3")
        .bind(status)
        .bind(error)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Finds a `web` source in `project_id` whose stored `url` matches
/// exactly (callers are expected to normalise before comparing), so a
/// re-save of the same page updates it instead of creating a duplicate.
pub async fn find_web_source_by_url(
    pool: &SqlitePool,
    project_id: &str,
    url: &str,
) -> DbResult<Option<SourceRecord>> {
    let row = sqlx::query(
        "SELECT * FROM sources WHERE project_id = ?1 AND kind = 'web' AND url = ?2 LIMIT 1",
    )
    .bind(project_id)
    .bind(url)
    .fetch_optional(pool)
    .await?;
    row.map(from_row).transpose().map_err(DbError::from)
}

/// Lists every source of `kind` across all projects, used by background
/// jobs (e.g. the law refresh task) that work across the whole instance
/// rather than one project at a time.
pub async fn list_by_kind(pool: &SqlitePool, kind: &str) -> DbResult<Vec<SourceRecord>> {
    let rows = sqlx::query("SELECT * FROM sources WHERE kind = ?1 ORDER BY created_at ASC")
        .bind(kind)
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|r| from_row(r).map_err(DbError::from))
        .collect()
}

/// Finds a source in `project_id` with this exact (already normalised)
/// DOI, so importing the same literature hit twice returns the existing
/// source instead of creating a duplicate.
pub async fn find_source_by_doi(
    pool: &SqlitePool,
    project_id: &str,
    doi: &str,
) -> DbResult<Option<SourceRecord>> {
    let row = sqlx::query("SELECT * FROM sources WHERE project_id = ?1 AND doi = ?2 LIMIT 1")
        .bind(project_id)
        .bind(doi)
        .fetch_optional(pool)
        .await?;
    row.map(from_row).transpose().map_err(DbError::from)
}

/// Finds a source in `project_id` with this exact Zotero item key, so
/// importing the same Zotero item twice returns the existing source
/// instead of creating a duplicate.
pub async fn find_source_by_zotero_key(
    pool: &SqlitePool,
    project_id: &str,
    zotero_key: &str,
) -> DbResult<Option<SourceRecord>> {
    let row =
        sqlx::query("SELECT * FROM sources WHERE project_id = ?1 AND zotero_key = ?2 LIMIT 1")
            .bind(project_id)
            .bind(zotero_key)
            .fetch_optional(pool)
            .await?;
    row.map(from_row).transpose().map_err(DbError::from)
}

/// Sets the Zotero item key and (optionally) the Better-BibTeX citekey
/// on a source, once it is known.
pub async fn set_zotero_key(
    pool: &SqlitePool,
    id: &str,
    zotero_key: &str,
    citekey: Option<&str>,
) -> DbResult<()> {
    sqlx::query("UPDATE sources SET zotero_key = ?1, citekey = ?2 WHERE id = ?3")
        .bind(zotero_key)
        .bind(citekey)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Creates a source with its bibliographic fields already filled in, for
/// literature imports (uploads/web saves fill those in later via
/// `update`). `authors` is the already-serialised JSON array.
#[allow(clippy::too_many_arguments)]
pub async fn create_bibliographic(
    pool: &SqlitePool,
    project_id: &str,
    kind: &str,
    title: &str,
    authors: Option<&str>,
    year: Option<i64>,
    doi: Option<&str>,
    url: Option<&str>,
) -> DbResult<SourceRecord> {
    let id = new_id();
    let created_at = now_rfc3339();
    sqlx::query(
        "INSERT INTO sources (id, project_id, kind, title, authors, year, doi, url, status, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9)",
    )
    .bind(&id)
    .bind(project_id)
    .bind(kind)
    .bind(title)
    .bind(authors)
    .bind(year)
    .bind(doi)
    .bind(url)
    .bind(&created_at)
    .execute(pool)
    .await?;
    get(pool, &id).await
}

pub async fn set_fetched_at(pool: &SqlitePool, id: &str, fetched_at: &str) -> DbResult<()> {
    sqlx::query("UPDATE sources SET fetched_at = ?1 WHERE id = ?2")
        .bind(fetched_at)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn set_file_path(pool: &SqlitePool, id: &str, file_path: &str) -> DbResult<()> {
    sqlx::query("UPDATE sources SET file_path = ?1 WHERE id = ?2")
        .bind(file_path)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn set_meta(pool: &SqlitePool, id: &str, meta: &str) -> DbResult<()> {
    sqlx::query("UPDATE sources SET meta = ?1 WHERE id = ?2")
        .bind(meta)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Deletes the source row (its chunks cascade). Returns the row as it was
/// just before deletion so the caller can remove the stored file and tell
/// the indexer.
pub async fn delete(pool: &SqlitePool, id: &str) -> DbResult<SourceRecord> {
    let record = get(pool, id).await?;
    let result = sqlx::query("DELETE FROM sources WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(record)
}

pub async fn chunk_count(pool: &SqlitePool, source_id: &str) -> DbResult<i64> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chunks WHERE source_id = ?1")
        .bind(source_id)
        .fetch_one(pool)
        .await?;
    Ok(count)
}

#[derive(Debug, Clone)]
pub struct ChunkRecord {
    pub id: String,
    pub source_id: String,
    pub ordinal: i64,
    pub text: String,
    pub page_from: Option<i64>,
    pub page_to: Option<i64>,
    pub section: Option<String>,
    pub token_count: i64,
}

fn chunk_from_row(row: SqliteRow) -> Result<ChunkRecord, sqlx::Error> {
    Ok(ChunkRecord {
        id: row.try_get("id")?,
        source_id: row.try_get("source_id")?,
        ordinal: row.try_get("ordinal")?,
        text: row.try_get("text")?,
        page_from: row.try_get("page_from")?,
        page_to: row.try_get("page_to")?,
        section: row.try_get("section")?,
        token_count: row.try_get("token_count")?,
    })
}

/// Replaces every chunk belonging to `source_id` with `drafts`, in one
/// transaction, so a re-ingest never leaves a half-written chunk set.
pub async fn replace_chunks(
    pool: &SqlitePool,
    source_id: &str,
    drafts: &[ChunkDraft],
) -> DbResult<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM chunks WHERE source_id = ?1")
        .bind(source_id)
        .execute(&mut *tx)
        .await?;
    for draft in drafts {
        sqlx::query(
            "INSERT INTO chunks (id, source_id, ordinal, text, page_from, page_to, section, token_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )
        .bind(new_id())
        .bind(source_id)
        .bind(draft.ordinal)
        .bind(&draft.text)
        .bind(draft.page_from.map(|p| p as i64))
        .bind(draft.page_to.map(|p| p as i64))
        .bind(&draft.section)
        .bind(draft.token_count)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn list_chunks(
    pool: &SqlitePool,
    source_id: &str,
    offset: i64,
    limit: i64,
) -> DbResult<Vec<ChunkRecord>> {
    let rows = sqlx::query(
        "SELECT * FROM chunks WHERE source_id = ?1 ORDER BY ordinal ASC LIMIT ?2 OFFSET ?3",
    )
    .bind(source_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|r| chunk_from_row(r).map_err(DbError::from))
        .collect()
}

/// Loads the text of every chunk in `ids`, keyed by chunk id. Ids that
/// don't exist (anymore) are silently left out of the map.
pub async fn chunk_texts_by_ids(
    pool: &SqlitePool,
    ids: &[String],
) -> DbResult<std::collections::HashMap<String, String>> {
    let mut out = std::collections::HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let query = format!("SELECT id, text FROM chunks WHERE id IN ({placeholders})");
    // Only the number of placeholders varies; the ids themselves are bound.
    let mut q = sqlx::query_as::<_, (String, String)>(sqlx::AssertSqlSafe(query));
    for id in ids {
        q = q.bind(id);
    }
    let rows = q.fetch_all(pool).await?;
    for (id, text) in rows {
        out.insert(id, text);
    }
    Ok(out)
}

pub async fn get_chunk(pool: &SqlitePool, id: &str) -> DbResult<ChunkRecord> {
    let row = sqlx::query("SELECT * FROM chunks WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or(DbError::NotFound)?;
    Ok(chunk_from_row(row)?)
}

/// Returns the ids of the chunk immediately before and after `id` within
/// its source, by ordinal.
pub async fn chunk_neighbors(
    pool: &SqlitePool,
    chunk: &ChunkRecord,
) -> DbResult<(Option<String>, Option<String>)> {
    let prev: Option<String> = sqlx::query_scalar(
        "SELECT id FROM chunks WHERE source_id = ?1 AND ordinal < ?2 ORDER BY ordinal DESC LIMIT 1",
    )
    .bind(&chunk.source_id)
    .bind(chunk.ordinal)
    .fetch_optional(pool)
    .await?;
    let next: Option<String> = sqlx::query_scalar(
        "SELECT id FROM chunks WHERE source_id = ?1 AND ordinal > ?2 ORDER BY ordinal ASC LIMIT 1",
    )
    .bind(&chunk.source_id)
    .bind(chunk.ordinal)
    .fetch_optional(pool)
    .await?;
    Ok((prev, next))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{init_test_pool, projects};

    #[tokio::test]
    async fn create_and_get_roundtrip() {
        let pool = init_test_pool().await;
        let p = projects::create(&pool, "p", "research", None, None, None)
            .await
            .unwrap();
        let s = create(&pool, &p.id, "pdf", "My Paper", Some("p/sources/x.pdf"))
            .await
            .unwrap();
        assert_eq!(s.status, "pending");
        let fetched = get(&pool, &s.id).await.unwrap();
        assert_eq!(fetched.title, "My Paper");
    }

    #[tokio::test]
    async fn deleting_project_cascades_to_sources_and_chunks() {
        let pool = init_test_pool().await;
        let p = projects::create(&pool, "p", "general", None, None, None)
            .await
            .unwrap();
        let s = create(&pool, &p.id, "text", "note", None).await.unwrap();
        replace_chunks(
            &pool,
            &s.id,
            &[ChunkDraft {
                ordinal: 0,
                text: "hello".into(),
                page_from: None,
                page_to: None,
                section: None,
                token_count: 2,
            }],
        )
        .await
        .unwrap();
        projects::delete(&pool, &p.id).await.unwrap();
        assert!(matches!(get(&pool, &s.id).await, Err(DbError::NotFound)));
        assert_eq!(chunk_count(&pool, &s.id).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn fts_index_stays_in_sync_with_chunk_inserts_and_deletes() {
        let pool = init_test_pool().await;
        let p = projects::create(&pool, "p", "general", None, None, None)
            .await
            .unwrap();
        let s = create(&pool, &p.id, "text", "note", None).await.unwrap();
        replace_chunks(
            &pool,
            &s.id,
            &[ChunkDraft {
                ordinal: 0,
                text: "Besonderes Suchwort hier".into(),
                page_from: None,
                page_to: None,
                section: None,
                token_count: 4,
            }],
        )
        .await
        .unwrap();

        let hits: Vec<(i64,)> =
            sqlx::query_as("SELECT rowid FROM chunks_fts WHERE chunks_fts MATCH ?1")
                .bind("Suchwort")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(hits.len(), 1);

        replace_chunks(&pool, &s.id, &[]).await.unwrap();
        let hits_after: Vec<(i64,)> =
            sqlx::query_as("SELECT rowid FROM chunks_fts WHERE chunks_fts MATCH ?1")
                .bind("Suchwort")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(hits_after.is_empty());
    }
}
