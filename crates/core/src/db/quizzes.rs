use serde_json::{json, Value};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use super::{new_id, now_rfc3339, DbError, DbResult};

#[derive(Debug, Clone)]
pub struct QuizRecord {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub questions: Value,
    pub source_refs: Value,
    pub created_at: String,
}

fn from_row(row: SqliteRow) -> Result<QuizRecord, sqlx::Error> {
    let questions: String = row.try_get("questions")?;
    let source_refs: String = row.try_get("source_refs")?;
    Ok(QuizRecord {
        id: row.try_get("id")?,
        project_id: row.try_get("project_id")?,
        title: row.try_get("title")?,
        questions: serde_json::from_str(&questions).unwrap_or_else(|_| json!([])),
        source_refs: serde_json::from_str(&source_refs).unwrap_or_else(|_| json!([])),
        created_at: row.try_get("created_at")?,
    })
}

pub async fn create(
    pool: &SqlitePool,
    project_id: &str,
    title: &str,
    questions: &Value,
    source_refs: &Value,
) -> DbResult<QuizRecord> {
    let id = new_id();
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO quizzes (id, project_id, title, questions, source_refs, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .bind(&id)
    .bind(project_id)
    .bind(title)
    .bind(serde_json::to_string(questions).unwrap_or_else(|_| "[]".to_string()))
    .bind(serde_json::to_string(source_refs).unwrap_or_else(|_| "[]".to_string()))
    .bind(now)
    .execute(pool)
    .await?;
    get(pool, &id).await
}

pub async fn get(pool: &SqlitePool, id: &str) -> DbResult<QuizRecord> {
    let row = sqlx::query("SELECT * FROM quizzes WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    let row = row.ok_or(DbError::NotFound)?;
    from_row(row).map_err(DbError::from)
}

pub async fn list_for_project(pool: &SqlitePool, project_id: &str) -> DbResult<Vec<QuizRecord>> {
    let rows = sqlx::query("SELECT * FROM quizzes WHERE project_id = ?1 ORDER BY created_at DESC")
        .bind(project_id)
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|r| from_row(r).map_err(DbError::from))
        .collect()
}

pub async fn delete(pool: &SqlitePool, id: &str) -> DbResult<()> {
    let result = sqlx::query("DELETE FROM quizzes WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}
