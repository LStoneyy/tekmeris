use serde_json::Value;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use super::{new_id, now_rfc3339, DbError, DbResult};

#[derive(Debug, Clone)]
pub struct MessageRecord {
    pub id: String,
    pub chat_id: String,
    pub role: String,
    pub content: String,
    pub reasoning: Option<String>,
    pub tool_calls: Option<Value>,
    pub citations: Option<Value>,
    pub model_id: Option<String>,
    pub created_at: String,
}

fn from_row(row: SqliteRow) -> Result<MessageRecord, sqlx::Error> {
    let tool_calls: Option<String> = row.try_get("tool_calls")?;
    let citations: Option<String> = row.try_get("citations")?;
    Ok(MessageRecord {
        id: row.try_get("id")?,
        chat_id: row.try_get("chat_id")?,
        role: row.try_get("role")?,
        content: row.try_get("content")?,
        reasoning: row.try_get("reasoning")?,
        tool_calls: tool_calls.and_then(|s| serde_json::from_str(&s).ok()),
        citations: citations.and_then(|s| serde_json::from_str(&s).ok()),
        model_id: row.try_get("model_id")?,
        created_at: row.try_get("created_at")?,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn create(
    pool: &SqlitePool,
    chat_id: &str,
    role: &str,
    content: &str,
    reasoning: Option<&str>,
    tool_calls: Option<&Value>,
    citations: Option<&Value>,
    model_id: Option<&str>,
) -> DbResult<MessageRecord> {
    let id = new_id();
    let created_at = now_rfc3339();
    let tool_calls_str = tool_calls.map(|v| serde_json::to_string(v).unwrap());
    let citations_str = citations.map(|v| serde_json::to_string(v).unwrap());
    sqlx::query(
        "INSERT INTO messages (id, chat_id, role, content, reasoning, tool_calls, citations, model_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )
    .bind(&id)
    .bind(chat_id)
    .bind(role)
    .bind(content)
    .bind(reasoning)
    .bind(tool_calls_str)
    .bind(citations_str)
    .bind(model_id)
    .bind(&created_at)
    .execute(pool)
    .await?;
    get(pool, &id).await
}

pub async fn list_for_chat(pool: &SqlitePool, chat_id: &str) -> DbResult<Vec<MessageRecord>> {
    let rows = sqlx::query("SELECT * FROM messages WHERE chat_id = ?1 ORDER BY created_at ASC")
        .bind(chat_id)
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|r| from_row(r).map_err(DbError::from))
        .collect()
}

pub async fn get(pool: &SqlitePool, id: &str) -> DbResult<MessageRecord> {
    let row = sqlx::query("SELECT * FROM messages WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or(DbError::NotFound)?;
    Ok(from_row(row)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{chats, init_test_pool, projects};

    #[tokio::test]
    async fn create_and_list_in_order() {
        let pool = init_test_pool().await;
        let project = projects::create(&pool, "p", "general", None, None, None)
            .await
            .unwrap();
        let chat = chats::create(&pool, &project.id, None).await.unwrap();
        create(&pool, &chat.id, "user", "first", None, None, None, None)
            .await
            .unwrap();
        create(
            &pool,
            &chat.id,
            "assistant",
            "second",
            Some("thinking"),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let msgs = list_for_chat(&pool, &chat.id).await.unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].content, "first");
        assert_eq!(msgs[1].reasoning.as_deref(), Some("thinking"));
    }
}
