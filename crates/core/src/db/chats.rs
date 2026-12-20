use serde_json::Value;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use super::{new_id, now_rfc3339, DbError, DbResult};

#[derive(Debug, Clone)]
pub struct ChatRecord {
    pub id: String,
    pub project_id: String,
    pub title: Option<String>,
    pub source_filter: Option<Value>,
    pub created_at: String,
    /// Running summary of messages that fell out of the verbatim history
    /// window, if one has been made yet.
    pub summary: Option<String>,
    /// Id of the last message `summary` covers.
    pub summary_until: Option<String>,
}

fn from_row(row: SqliteRow) -> Result<ChatRecord, sqlx::Error> {
    let source_filter: Option<String> = row.try_get("source_filter")?;
    Ok(ChatRecord {
        id: row.try_get("id")?,
        project_id: row.try_get("project_id")?,
        title: row.try_get("title")?,
        source_filter: source_filter.and_then(|s| serde_json::from_str(&s).ok()),
        created_at: row.try_get("created_at")?,
        summary: row.try_get("summary")?,
        summary_until: row.try_get("summary_until")?,
    })
}

pub async fn create(
    pool: &SqlitePool,
    project_id: &str,
    title: Option<&str>,
) -> DbResult<ChatRecord> {
    let id = new_id();
    let created_at = now_rfc3339();
    sqlx::query(
        "INSERT INTO chats (id, project_id, title, source_filter, created_at) VALUES (?1, ?2, ?3, NULL, ?4)",
    )
    .bind(&id)
    .bind(project_id)
    .bind(title)
    .bind(&created_at)
    .execute(pool)
    .await?;
    get(pool, &id).await
}

pub async fn list_for_project(pool: &SqlitePool, project_id: &str) -> DbResult<Vec<ChatRecord>> {
    let rows = sqlx::query("SELECT * FROM chats WHERE project_id = ?1 ORDER BY created_at ASC")
        .bind(project_id)
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|r| from_row(r).map_err(DbError::from))
        .collect()
}

pub async fn get(pool: &SqlitePool, id: &str) -> DbResult<ChatRecord> {
    let row = sqlx::query("SELECT * FROM chats WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or(DbError::NotFound)?;
    Ok(from_row(row)?)
}

pub async fn set_title(pool: &SqlitePool, id: &str, title: &str) -> DbResult<ChatRecord> {
    sqlx::query("UPDATE chats SET title = ?1 WHERE id = ?2")
        .bind(title)
        .bind(id)
        .execute(pool)
        .await?;
    get(pool, id).await
}

/// Stores (or replaces) the running summary of everything up to and
/// including `until_message_id`.
pub async fn set_summary(
    pool: &SqlitePool,
    id: &str,
    summary: &str,
    until_message_id: &str,
) -> DbResult<ChatRecord> {
    sqlx::query("UPDATE chats SET summary = ?1, summary_until = ?2 WHERE id = ?3")
        .bind(summary)
        .bind(until_message_id)
        .bind(id)
        .execute(pool)
        .await?;
    get(pool, id).await
}

pub async fn delete(pool: &SqlitePool, id: &str) -> DbResult<()> {
    let result = sqlx::query("DELETE FROM chats WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{init_test_pool, messages, projects};

    async fn seed_project(pool: &sqlx::SqlitePool) -> String {
        projects::create(pool, "p", "general", None, None, None)
            .await
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn set_title_updates_record() {
        let pool = init_test_pool().await;
        let project_id = seed_project(&pool).await;
        let c = create(&pool, &project_id, None).await.unwrap();
        assert_eq!(c.title, None);
        let updated = set_title(&pool, &c.id, "Hello there").await.unwrap();
        assert_eq!(updated.title.as_deref(), Some("Hello there"));
    }

    #[tokio::test]
    async fn deleting_chat_cascades_to_messages() {
        let pool = init_test_pool().await;
        let project_id = seed_project(&pool).await;
        let c = create(&pool, &project_id, None).await.unwrap();
        let m = messages::create(&pool, &c.id, "user", "hi", None, None, None, None)
            .await
            .unwrap();
        delete(&pool, &c.id).await.unwrap();
        let err = messages::get(&pool, &m.id).await.unwrap_err();
        assert!(matches!(err, DbError::NotFound));
    }
}
