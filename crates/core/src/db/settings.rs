use std::collections::BTreeMap;

use serde_json::Value;
use sqlx::SqlitePool;

use super::{now_rfc3339, DbResult};

pub async fn get_all(pool: &SqlitePool) -> DbResult<BTreeMap<String, Value>> {
    let rows = sqlx::query_as::<_, (String, String)>("SELECT key, value FROM settings")
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(k, v)| (k, serde_json::from_str(&v).unwrap_or(Value::Null)))
        .collect())
}

pub async fn set(pool: &SqlitePool, key: &str, value: &Value) -> DbResult<()> {
    let value_str = serde_json::to_string(value).unwrap();
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(value_str)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_test_pool;
    use serde_json::json;

    #[tokio::test]
    async fn set_and_get_roundtrip() {
        let pool = init_test_pool().await;
        set(&pool, "theme", &json!("dark")).await.unwrap();
        let all = get_all(&pool).await.unwrap();
        assert_eq!(all.get("theme"), Some(&json!("dark")));
    }

    #[tokio::test]
    async fn set_overwrites_existing_key() {
        let pool = init_test_pool().await;
        set(&pool, "theme", &json!("dark")).await.unwrap();
        set(&pool, "theme", &json!("light")).await.unwrap();
        let all = get_all(&pool).await.unwrap();
        assert_eq!(all.get("theme"), Some(&json!("light")));
    }
}
