use serde_json::Value;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use super::{new_id, now_rfc3339, DbError, DbResult};

#[derive(Debug, Clone)]
pub struct ToolRunRecord {
    pub id: String,
    pub message_id: String,
    pub tool: String,
    pub input: Option<Value>,
    pub output: Option<Value>,
    pub duration_ms: Option<i64>,
    pub status: String,
    pub created_at: String,
}

fn from_row(row: SqliteRow) -> Result<ToolRunRecord, sqlx::Error> {
    let input: Option<String> = row.try_get("input")?;
    let output: Option<String> = row.try_get("output")?;
    Ok(ToolRunRecord {
        id: row.try_get("id")?,
        message_id: row.try_get("message_id")?,
        tool: row.try_get("tool")?,
        input: input.and_then(|s| serde_json::from_str(&s).ok()),
        output: output.and_then(|s| serde_json::from_str(&s).ok()),
        duration_ms: row.try_get("duration_ms")?,
        status: row.try_get("status")?,
        created_at: row.try_get("created_at")?,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn create(
    pool: &SqlitePool,
    message_id: &str,
    tool: &str,
    input: Option<&Value>,
    output: Option<&Value>,
    duration_ms: Option<i64>,
    status: &str,
) -> DbResult<ToolRunRecord> {
    let id = new_id();
    let created_at = now_rfc3339();
    let input_str = input.map(|v| serde_json::to_string(v).unwrap());
    let output_str = output.map(|v| serde_json::to_string(v).unwrap());
    sqlx::query(
        "INSERT INTO tool_runs (id, message_id, tool, input, output, duration_ms, status, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .bind(&id)
    .bind(message_id)
    .bind(tool)
    .bind(input_str)
    .bind(output_str)
    .bind(duration_ms)
    .bind(status)
    .bind(&created_at)
    .execute(pool)
    .await?;
    get(pool, &id).await
}

pub async fn get(pool: &SqlitePool, id: &str) -> DbResult<ToolRunRecord> {
    let row = sqlx::query("SELECT * FROM tool_runs WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or(DbError::NotFound)?;
    Ok(from_row(row)?)
}

pub async fn list_for_message(pool: &SqlitePool, message_id: &str) -> DbResult<Vec<ToolRunRecord>> {
    let rows = sqlx::query("SELECT * FROM tool_runs WHERE message_id = ?1 ORDER BY created_at ASC")
        .bind(message_id)
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|r| from_row(r).map_err(DbError::from))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{chats, init_test_pool, messages, projects};
    use serde_json::json;

    #[tokio::test]
    async fn create_and_list_for_message_in_order() {
        let pool = init_test_pool().await;
        let project = projects::create(&pool, "p", "general", None, None, None)
            .await
            .unwrap();
        let chat = chats::create(&pool, &project.id, None).await.unwrap();
        let message = messages::create(&pool, &chat.id, "assistant", "hi", None, None, None, None)
            .await
            .unwrap();

        create(
            &pool,
            &message.id,
            "search_sources",
            Some(&json!({"query": "Miete"})),
            Some(&json!({"summary": "2 Treffer"})),
            Some(42),
            "ok",
        )
        .await
        .unwrap();

        let runs = list_for_message(&pool, &message.id).await.unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].tool, "search_sources");
        assert_eq!(runs[0].status, "ok");
        assert_eq!(runs[0].duration_ms, Some(42));
        assert_eq!(runs[0].input.as_ref().unwrap()["query"], "Miete");
    }
}
