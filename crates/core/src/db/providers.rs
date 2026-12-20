use serde_json::Value;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use super::{new_id, now_rfc3339, DbError, DbResult};

#[derive(Debug, Clone)]
pub struct ProviderRecord {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub capabilities: Option<Value>,
    pub created_at: String,
}

fn from_row(row: SqliteRow) -> Result<ProviderRecord, sqlx::Error> {
    let capabilities: Option<String> = row.try_get("capabilities")?;
    Ok(ProviderRecord {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        kind: row.try_get("kind")?,
        base_url: row.try_get("base_url")?,
        api_key: row.try_get("api_key")?,
        capabilities: capabilities.and_then(|c| serde_json::from_str(&c).ok()),
        created_at: row.try_get("created_at")?,
    })
}

#[derive(Debug, Default)]
pub struct ProviderPatch {
    pub name: Option<String>,
    pub kind: Option<String>,
    pub base_url: Option<String>,
    /// `Some(None)` clears the key, `Some(Some(k))` sets it, `None` leaves it untouched.
    pub api_key: Option<Option<String>>,
}

pub async fn create(
    pool: &SqlitePool,
    name: &str,
    kind: &str,
    base_url: &str,
    api_key: Option<&str>,
) -> DbResult<ProviderRecord> {
    let id = new_id();
    let created_at = now_rfc3339();
    sqlx::query(
        "INSERT INTO providers (id, name, kind, base_url, api_key, capabilities, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
    )
    .bind(&id)
    .bind(name)
    .bind(kind)
    .bind(base_url)
    .bind(api_key)
    .bind(&created_at)
    .execute(pool)
    .await?;
    get(pool, &id).await
}

pub async fn list(pool: &SqlitePool) -> DbResult<Vec<ProviderRecord>> {
    let rows = sqlx::query("SELECT * FROM providers ORDER BY created_at ASC")
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|r| from_row(r).map_err(DbError::from))
        .collect()
}

pub async fn get(pool: &SqlitePool, id: &str) -> DbResult<ProviderRecord> {
    let row = sqlx::query("SELECT * FROM providers WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or(DbError::NotFound)?;
    Ok(from_row(row)?)
}

pub async fn update(pool: &SqlitePool, id: &str, patch: ProviderPatch) -> DbResult<ProviderRecord> {
    let current = get(pool, id).await?;
    let name = patch.name.unwrap_or(current.name);
    let kind = patch.kind.unwrap_or(current.kind);
    let base_url = patch.base_url.unwrap_or(current.base_url);
    let api_key = patch.api_key.unwrap_or(current.api_key);
    sqlx::query(
        "UPDATE providers SET name = ?1, kind = ?2, base_url = ?3, api_key = ?4 WHERE id = ?5",
    )
    .bind(name)
    .bind(kind)
    .bind(base_url)
    .bind(api_key)
    .bind(id)
    .execute(pool)
    .await?;
    get(pool, id).await
}

pub async fn set_capabilities(
    pool: &SqlitePool,
    id: &str,
    capabilities: &Value,
) -> DbResult<ProviderRecord> {
    let value_str = serde_json::to_string(capabilities).unwrap();
    sqlx::query("UPDATE providers SET capabilities = ?1 WHERE id = ?2")
        .bind(value_str)
        .bind(id)
        .execute(pool)
        .await?;
    get(pool, id).await
}

pub async fn delete(pool: &SqlitePool, id: &str) -> DbResult<()> {
    let result = sqlx::query("DELETE FROM providers WHERE id = ?1")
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
    use crate::db::init_test_pool;

    #[tokio::test]
    async fn create_and_get_roundtrip() {
        let pool = init_test_pool().await;
        let p = create(&pool, "LM Studio", "lmstudio", "http://host:1234/v1", None)
            .await
            .unwrap();
        let fetched = get(&pool, &p.id).await.unwrap();
        assert_eq!(fetched.name, "LM Studio");
        assert_eq!(fetched.api_key, None);
    }

    #[tokio::test]
    async fn update_can_clear_api_key() {
        let pool = init_test_pool().await;
        let p = create(&pool, "n", "openai_compat", "http://x", Some("secret"))
            .await
            .unwrap();
        let updated = update(
            &pool,
            &p.id,
            ProviderPatch {
                api_key: Some(None),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(updated.api_key, None);
    }

    #[tokio::test]
    async fn delete_missing_returns_not_found() {
        let pool = init_test_pool().await;
        let err = delete(&pool, "missing").await.unwrap_err();
        assert!(matches!(err, DbError::NotFound));
    }
}
