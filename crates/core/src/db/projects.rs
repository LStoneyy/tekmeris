use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use super::{new_id, now_rfc3339, DbError, DbResult};

#[derive(Debug, Clone)]
pub struct ProjectRecord {
    pub id: String,
    pub name: String,
    pub mode: String,
    pub citation_style: Option<String>,
    pub main_model_id: Option<String>,
    pub fast_model_id: Option<String>,
    pub created_at: String,
}

fn from_row(row: SqliteRow) -> Result<ProjectRecord, sqlx::Error> {
    Ok(ProjectRecord {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        mode: row.try_get("mode")?,
        citation_style: row.try_get("citation_style")?,
        main_model_id: row.try_get("main_model_id")?,
        fast_model_id: row.try_get("fast_model_id")?,
        created_at: row.try_get("created_at")?,
    })
}

#[derive(Debug, Default)]
pub struct ProjectPatch {
    pub name: Option<String>,
    pub mode: Option<String>,
    pub citation_style: Option<Option<String>>,
    pub main_model_id: Option<Option<String>>,
    pub fast_model_id: Option<Option<String>>,
}

pub async fn create(
    pool: &SqlitePool,
    name: &str,
    mode: &str,
    citation_style: Option<&str>,
    main_model_id: Option<&str>,
    fast_model_id: Option<&str>,
) -> DbResult<ProjectRecord> {
    let id = new_id();
    let created_at = now_rfc3339();
    sqlx::query(
        "INSERT INTO projects (id, name, mode, citation_style, main_model_id, fast_model_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(&id)
    .bind(name)
    .bind(mode)
    .bind(citation_style)
    .bind(main_model_id)
    .bind(fast_model_id)
    .bind(&created_at)
    .execute(pool)
    .await?;
    get(pool, &id).await
}

pub async fn list(pool: &SqlitePool) -> DbResult<Vec<ProjectRecord>> {
    let rows = sqlx::query("SELECT * FROM projects ORDER BY created_at ASC")
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|r| from_row(r).map_err(DbError::from))
        .collect()
}

pub async fn get(pool: &SqlitePool, id: &str) -> DbResult<ProjectRecord> {
    let row = sqlx::query("SELECT * FROM projects WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or(DbError::NotFound)?;
    Ok(from_row(row)?)
}

pub async fn update(pool: &SqlitePool, id: &str, patch: ProjectPatch) -> DbResult<ProjectRecord> {
    let current = get(pool, id).await?;
    let name = patch.name.unwrap_or(current.name);
    let mode = patch.mode.unwrap_or(current.mode);
    let citation_style = patch.citation_style.unwrap_or(current.citation_style);
    let main_model_id = patch.main_model_id.unwrap_or(current.main_model_id);
    let fast_model_id = patch.fast_model_id.unwrap_or(current.fast_model_id);
    sqlx::query(
        "UPDATE projects SET name = ?1, mode = ?2, citation_style = ?3, main_model_id = ?4, fast_model_id = ?5 WHERE id = ?6",
    )
    .bind(name)
    .bind(mode)
    .bind(citation_style)
    .bind(main_model_id)
    .bind(fast_model_id)
    .bind(id)
    .execute(pool)
    .await?;
    get(pool, id).await
}

pub async fn delete(pool: &SqlitePool, id: &str) -> DbResult<()> {
    let result = sqlx::query("DELETE FROM projects WHERE id = ?1")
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
    use crate::db::{chats, init_test_pool};

    #[tokio::test]
    async fn create_and_get_roundtrip() {
        let pool = init_test_pool().await;
        let p = create(&pool, "Thesis", "research", Some("apa"), None, None)
            .await
            .unwrap();
        let fetched = get(&pool, &p.id).await.unwrap();
        assert_eq!(fetched.name, "Thesis");
        assert_eq!(fetched.mode, "research");
    }

    #[tokio::test]
    async fn deleting_project_cascades_to_chats() {
        let pool = init_test_pool().await;
        let p = create(&pool, "p", "general", None, None, None)
            .await
            .unwrap();
        let c = chats::create(&pool, &p.id, None).await.unwrap();
        delete(&pool, &p.id).await.unwrap();
        let err = chats::get(&pool, &c.id).await.unwrap_err();
        assert!(matches!(err, DbError::NotFound));
    }
}
