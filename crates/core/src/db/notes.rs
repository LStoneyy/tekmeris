use serde_json::{json, Value};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use super::{new_id, now_rfc3339, DbError, DbResult};

#[derive(Debug, Clone)]
pub struct NoteRecord {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub source_id: Option<String>,
    pub source_refs: Value,
    pub created_at: String,
    pub updated_at: String,
}

fn from_row(row: SqliteRow) -> Result<NoteRecord, sqlx::Error> {
    let source_refs: String = row.try_get("source_refs")?;
    Ok(NoteRecord {
        id: row.try_get("id")?,
        project_id: row.try_get("project_id")?,
        kind: row.try_get("kind")?,
        title: row.try_get("title")?,
        body: row.try_get("body")?,
        source_id: row.try_get("source_id")?,
        source_refs: serde_json::from_str(&source_refs).unwrap_or_else(|_| json!([])),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn create(
    pool: &SqlitePool,
    project_id: &str,
    kind: &str,
    title: &str,
    body: &str,
    source_id: Option<&str>,
    source_refs: &Value,
) -> DbResult<NoteRecord> {
    let id = new_id();
    let now = now_rfc3339();
    let refs = serde_json::to_string(source_refs).unwrap_or_else(|_| "[]".to_string());
    sqlx::query(
        "INSERT INTO notes (id, project_id, kind, title, body, source_id, source_refs, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
    )
    .bind(&id)
    .bind(project_id)
    .bind(kind)
    .bind(title)
    .bind(body)
    .bind(source_id)
    .bind(refs)
    .bind(&now)
    .execute(pool)
    .await?;
    get(pool, &id).await
}

pub async fn get(pool: &SqlitePool, id: &str) -> DbResult<NoteRecord> {
    let row = sqlx::query("SELECT * FROM notes WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    let row = row.ok_or(DbError::NotFound)?;
    from_row(row).map_err(DbError::from)
}

pub async fn list_for_project(pool: &SqlitePool, project_id: &str) -> DbResult<Vec<NoteRecord>> {
    let rows = sqlx::query("SELECT * FROM notes WHERE project_id = ?1 ORDER BY created_at DESC")
        .bind(project_id)
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|r| from_row(r).map_err(DbError::from))
        .collect()
}

#[derive(Debug, Default)]
pub struct NotePatch {
    pub title: Option<String>,
    pub body: Option<String>,
}

pub async fn update(pool: &SqlitePool, id: &str, patch: NotePatch) -> DbResult<NoteRecord> {
    let current = get(pool, id).await?;
    let title = patch.title.unwrap_or(current.title);
    let body = patch.body.unwrap_or(current.body);
    let now = now_rfc3339();
    sqlx::query("UPDATE notes SET title = ?1, body = ?2, updated_at = ?3 WHERE id = ?4")
        .bind(title)
        .bind(body)
        .bind(now)
        .bind(id)
        .execute(pool)
        .await?;
    get(pool, id).await
}

pub async fn delete(pool: &SqlitePool, id: &str) -> DbResult<()> {
    let result = sqlx::query("DELETE FROM notes WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}
