use serde_json::Value;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use super::{new_id, now_rfc3339, DbError, DbResult};

#[derive(Debug, Clone)]
pub struct ModelRecord {
    pub id: String,
    pub provider_id: String,
    pub name: String,
    pub role: String,
    pub context_len: Option<i64>,
    pub capabilities: Option<Value>,
    pub created_at: String,
}

fn from_row(row: SqliteRow) -> Result<ModelRecord, sqlx::Error> {
    let capabilities: Option<String> = row.try_get("capabilities")?;
    Ok(ModelRecord {
        id: row.try_get("id")?,
        provider_id: row.try_get("provider_id")?,
        name: row.try_get("name")?,
        role: row.try_get("role")?,
        context_len: row.try_get("context_len")?,
        capabilities: capabilities.and_then(|c| serde_json::from_str(&c).ok()),
        created_at: row.try_get("created_at")?,
    })
}

#[derive(Debug, Default)]
pub struct ModelPatch {
    pub name: Option<String>,
    pub role: Option<String>,
    pub context_len: Option<Option<i64>>,
}

pub async fn create(
    pool: &SqlitePool,
    provider_id: &str,
    name: &str,
    role: &str,
    context_len: Option<i64>,
) -> DbResult<ModelRecord> {
    let id = new_id();
    let created_at = now_rfc3339();
    sqlx::query(
        "INSERT INTO models (id, provider_id, name, role, context_len, capabilities, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
    )
    .bind(&id)
    .bind(provider_id)
    .bind(name)
    .bind(role)
    .bind(context_len)
    .bind(&created_at)
    .execute(pool)
    .await?;
    get(pool, &id).await
}

pub async fn list(pool: &SqlitePool, provider_id: Option<&str>) -> DbResult<Vec<ModelRecord>> {
    let rows = match provider_id {
        Some(pid) => {
            sqlx::query("SELECT * FROM models WHERE provider_id = ?1 ORDER BY created_at ASC")
                .bind(pid)
                .fetch_all(pool)
                .await?
        }
        None => {
            sqlx::query("SELECT * FROM models ORDER BY created_at ASC")
                .fetch_all(pool)
                .await?
        }
    };
    rows.into_iter()
        .map(|r| from_row(r).map_err(DbError::from))
        .collect()
}

pub async fn get(pool: &SqlitePool, id: &str) -> DbResult<ModelRecord> {
    let row = sqlx::query("SELECT * FROM models WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or(DbError::NotFound)?;
    Ok(from_row(row)?)
}

pub async fn update(pool: &SqlitePool, id: &str, patch: ModelPatch) -> DbResult<ModelRecord> {
    let current = get(pool, id).await?;
    let name = patch.name.unwrap_or(current.name);
    let role = patch.role.unwrap_or(current.role);
    let context_len = patch.context_len.unwrap_or(current.context_len);
    sqlx::query("UPDATE models SET name = ?1, role = ?2, context_len = ?3 WHERE id = ?4")
        .bind(name)
        .bind(role)
        .bind(context_len)
        .bind(id)
        .execute(pool)
        .await?;
    get(pool, id).await
}

pub async fn set_capabilities(
    pool: &SqlitePool,
    id: &str,
    capabilities: &Value,
) -> DbResult<ModelRecord> {
    let value_str = serde_json::to_string(capabilities).unwrap();
    sqlx::query("UPDATE models SET capabilities = ?1 WHERE id = ?2")
        .bind(value_str)
        .bind(id)
        .execute(pool)
        .await?;
    get(pool, id).await
}

pub async fn delete(pool: &SqlitePool, id: &str) -> DbResult<()> {
    let result = sqlx::query("DELETE FROM models WHERE id = ?1")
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
    use crate::db::{init_test_pool, providers};

    async fn seed_provider(pool: &sqlx::SqlitePool) -> String {
        providers::create(pool, "p", "openai_compat", "http://x", None)
            .await
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn create_list_and_filter_by_provider() {
        let pool = init_test_pool().await;
        let provider_id = seed_provider(&pool).await;
        create(&pool, &provider_id, "qwen", "main", Some(32768))
            .await
            .unwrap();
        let all = list(&pool, None).await.unwrap();
        assert_eq!(all.len(), 1);
        let filtered = list(&pool, Some(&provider_id)).await.unwrap();
        assert_eq!(filtered.len(), 1);
        let none = list(&pool, Some("other")).await.unwrap();
        assert!(none.is_empty());
    }

    #[tokio::test]
    async fn deleting_provider_cascades_to_models() {
        let pool = init_test_pool().await;
        let provider_id = seed_provider(&pool).await;
        let m = create(&pool, &provider_id, "qwen", "main", None)
            .await
            .unwrap();
        providers::delete(&pool, &provider_id).await.unwrap();
        let err = get(&pool, &m.id).await.unwrap_err();
        assert!(matches!(err, DbError::NotFound));
    }
}
