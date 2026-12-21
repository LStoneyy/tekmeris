use serde_json::{json, Value};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use super::{new_id, now_rfc3339, DbError, DbResult};

#[derive(Debug, Clone)]
pub struct CardRecord {
    pub id: String,
    pub project_id: String,
    pub front: String,
    pub back: String,
    pub source_refs: Value,
    pub fsrs_state: Value,
    pub due_at: String,
    pub suspended: bool,
    pub created_at: String,
    pub updated_at: String,
}

fn from_row(row: SqliteRow) -> Result<CardRecord, sqlx::Error> {
    let source_refs: String = row.try_get("source_refs")?;
    let fsrs_state: String = row.try_get("fsrs_state")?;
    let suspended: i64 = row.try_get("suspended")?;
    Ok(CardRecord {
        id: row.try_get("id")?,
        project_id: row.try_get("project_id")?,
        front: row.try_get("front")?,
        back: row.try_get("back")?,
        source_refs: serde_json::from_str(&source_refs).unwrap_or_else(|_| json!([])),
        fsrs_state: serde_json::from_str(&fsrs_state).unwrap_or_else(|_| json!({})),
        due_at: row.try_get("due_at")?,
        suspended: suspended != 0,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn create(
    pool: &SqlitePool,
    project_id: &str,
    front: &str,
    back: &str,
    source_refs: &Value,
    fsrs_state: &Value,
    due_at: &str,
) -> DbResult<CardRecord> {
    let id = new_id();
    let now = now_rfc3339();
    let refs = serde_json::to_string(source_refs).unwrap_or_else(|_| "[]".to_string());
    let state = serde_json::to_string(fsrs_state).unwrap_or_else(|_| "{}".to_string());
    sqlx::query(
        "INSERT INTO cards (id, project_id, front, back, source_refs, fsrs_state, due_at, suspended, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?8)",
    )
    .bind(&id)
    .bind(project_id)
    .bind(front)
    .bind(back)
    .bind(refs)
    .bind(state)
    .bind(due_at)
    .bind(&now)
    .execute(pool)
    .await?;
    get(pool, &id).await
}

pub async fn get(pool: &SqlitePool, id: &str) -> DbResult<CardRecord> {
    let row = sqlx::query("SELECT * FROM cards WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    let row = row.ok_or(DbError::NotFound)?;
    from_row(row).map_err(DbError::from)
}

/// Lists a project's cards. When `due_before` is set, only cards that are
/// not suspended and whose `due_at` is at or before it are returned
/// (ties broken by `due_at` ascending).
pub async fn list_for_project(
    pool: &SqlitePool,
    project_id: &str,
    due_before: Option<&str>,
) -> DbResult<Vec<CardRecord>> {
    let rows = match due_before {
        Some(now) => {
            sqlx::query(
                "SELECT * FROM cards WHERE project_id = ?1 AND suspended = 0 AND due_at <= ?2 ORDER BY due_at ASC",
            )
            .bind(project_id)
            .bind(now)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query("SELECT * FROM cards WHERE project_id = ?1 ORDER BY due_at ASC")
                .bind(project_id)
                .fetch_all(pool)
                .await?
        }
    };
    rows.into_iter()
        .map(|r| from_row(r).map_err(DbError::from))
        .collect()
}

#[derive(Debug, Default)]
pub struct CardPatch {
    pub front: Option<String>,
    pub back: Option<String>,
    pub suspended: Option<bool>,
}

pub async fn update(pool: &SqlitePool, id: &str, patch: CardPatch) -> DbResult<CardRecord> {
    let current = get(pool, id).await?;
    let front = patch.front.unwrap_or(current.front);
    let back = patch.back.unwrap_or(current.back);
    let suspended = patch.suspended.unwrap_or(current.suspended);
    let now = now_rfc3339();
    sqlx::query(
        "UPDATE cards SET front = ?1, back = ?2, suspended = ?3, updated_at = ?4 WHERE id = ?5",
    )
    .bind(front)
    .bind(back)
    .bind(suspended as i64)
    .bind(now)
    .bind(id)
    .execute(pool)
    .await?;
    get(pool, id).await
}

/// Writes back the card's state after a review (stays separate from
/// `update` since a review never touches front/back/suspended).
pub async fn apply_review(
    pool: &SqlitePool,
    id: &str,
    fsrs_state: &Value,
    due_at: &str,
) -> DbResult<CardRecord> {
    let state = serde_json::to_string(fsrs_state).unwrap_or_else(|_| "{}".to_string());
    let now = now_rfc3339();
    sqlx::query("UPDATE cards SET fsrs_state = ?1, due_at = ?2, updated_at = ?3 WHERE id = ?4")
        .bind(state)
        .bind(due_at)
        .bind(now)
        .bind(id)
        .execute(pool)
        .await?;
    get(pool, id).await
}

pub async fn delete(pool: &SqlitePool, id: &str) -> DbResult<()> {
    let result = sqlx::query("DELETE FROM cards WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}

pub async fn create_review(
    pool: &SqlitePool,
    card_id: &str,
    rating: i64,
    state_before: &Value,
    state_after: &Value,
) -> DbResult<()> {
    let id = new_id();
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO card_reviews (id, card_id, rating, reviewed_at, state_before, state_after)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .bind(id)
    .bind(card_id)
    .bind(rating)
    .bind(now)
    .bind(serde_json::to_string(state_before).unwrap_or_else(|_| "{}".to_string()))
    .bind(serde_json::to_string(state_after).unwrap_or_else(|_| "{}".to_string()))
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct CardStats {
    pub total: usize,
    pub due: usize,
    pub new: usize,
    pub learning: usize,
    pub review: usize,
    pub suspended: usize,
}

/// Computes stats in Rust rather than in SQL: the FSRS state's lifecycle
/// tag lives inside the `fsrs_state` JSON blob, not in its own column.
pub async fn stats(pool: &SqlitePool, project_id: &str, now: &str) -> DbResult<CardStats> {
    let cards = list_for_project(pool, project_id, None).await?;
    let mut stats = CardStats {
        total: cards.len(),
        ..Default::default()
    };
    for card in &cards {
        if card.suspended {
            stats.suspended += 1;
            continue;
        }
        if card.due_at.as_str() <= now {
            stats.due += 1;
        }
        match card.fsrs_state.get("state").and_then(|v| v.as_str()) {
            Some("new") => stats.new += 1,
            Some("learning") | Some("relearning") => stats.learning += 1,
            Some("review") => stats.review += 1,
            _ => {}
        }
    }
    Ok(stats)
}
