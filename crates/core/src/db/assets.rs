//! Documents as project assets: a named, versioned document per row in
//! `assets`, with each render attempt recorded as an immutable row in
//! `asset_versions`. Only `add_version` writes to both tables, inside a
//! transaction, so `current_version`/`updated_at` never drift from the
//! highest version actually stored.

use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use super::{new_id, now_rfc3339, DbError, DbResult};

#[derive(Debug, Clone)]
pub struct AssetRecord {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub title: String,
    pub current_version: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct AssetVersionRecord {
    pub id: String,
    pub asset_id: String,
    pub version: i64,
    pub source_path: Option<String>,
    pub output_path: Option<String>,
    pub preview_count: i64,
    pub status: String,
    pub error: Option<String>,
    pub created_by_message_id: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
}

fn asset_from_row(row: SqliteRow) -> Result<AssetRecord, sqlx::Error> {
    Ok(AssetRecord {
        id: row.try_get("id")?,
        project_id: row.try_get("project_id")?,
        kind: row.try_get("kind")?,
        title: row.try_get("title")?,
        current_version: row.try_get("current_version")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn version_from_row(row: SqliteRow) -> Result<AssetVersionRecord, sqlx::Error> {
    Ok(AssetVersionRecord {
        id: row.try_get("id")?,
        asset_id: row.try_get("asset_id")?,
        version: row.try_get("version")?,
        source_path: row.try_get("source_path")?,
        output_path: row.try_get("output_path")?,
        preview_count: row.try_get("preview_count")?,
        status: row.try_get("status")?,
        error: row.try_get("error")?,
        created_by_message_id: row.try_get("created_by_message_id")?,
        note: row.try_get("note")?,
        created_at: row.try_get("created_at")?,
    })
}

/// Creates a new, version-less asset (`current_version = 0`). Callers add
/// the first version separately via [`add_version`].
pub async fn create(
    pool: &SqlitePool,
    project_id: &str,
    kind: &str,
    title: &str,
) -> DbResult<AssetRecord> {
    let id = new_id();
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO assets (id, project_id, kind, title, current_version, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 0, ?5, ?5)",
    )
    .bind(&id)
    .bind(project_id)
    .bind(kind)
    .bind(title)
    .bind(&now)
    .execute(pool)
    .await?;
    get(pool, &id).await
}

pub async fn get(pool: &SqlitePool, id: &str) -> DbResult<AssetRecord> {
    let row = sqlx::query("SELECT * FROM assets WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    let row = row.ok_or(DbError::NotFound)?;
    asset_from_row(row).map_err(DbError::from)
}

pub async fn list_for_project(pool: &SqlitePool, project_id: &str) -> DbResult<Vec<AssetRecord>> {
    let rows = sqlx::query("SELECT * FROM assets WHERE project_id = ?1 ORDER BY created_at DESC")
        .bind(project_id)
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|r| asset_from_row(r).map_err(DbError::from))
        .collect()
}

pub async fn rename(pool: &SqlitePool, id: &str, title: &str) -> DbResult<AssetRecord> {
    let now = now_rfc3339();
    let result = sqlx::query("UPDATE assets SET title = ?1, updated_at = ?2 WHERE id = ?3")
        .bind(title)
        .bind(now)
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    get(pool, id).await
}

pub async fn delete(pool: &SqlitePool, id: &str) -> DbResult<()> {
    let result = sqlx::query("DELETE FROM assets WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}

/// Allocates the next version number for `asset_id` and inserts it as
/// `status = 'rendering'` (the caller writes the source file and renders
/// before calling [`set_version_result`]), bumping the asset's
/// `current_version`/`updated_at` in the same transaction so neither can
/// drift from the other even if two versions are added concurrently.
pub async fn add_version(
    pool: &SqlitePool,
    asset_id: &str,
    source_path: Option<&str>,
    note: Option<&str>,
    created_by_message_id: Option<&str>,
) -> DbResult<AssetVersionRecord> {
    let mut tx = pool.begin().await?;

    let asset = sqlx::query("SELECT current_version FROM assets WHERE id = ?1")
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(DbError::NotFound)?;
    let current_version: i64 = asset.try_get("current_version")?;
    let next_version = current_version + 1;

    let id = new_id();
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO asset_versions
         (id, asset_id, version, source_path, output_path, preview_count, status, error, created_by_message_id, note, created_at)
         VALUES (?1, ?2, ?3, ?4, NULL, 0, 'rendering', NULL, ?5, ?6, ?7)",
    )
    .bind(&id)
    .bind(asset_id)
    .bind(next_version)
    .bind(source_path)
    .bind(created_by_message_id)
    .bind(note)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query("UPDATE assets SET current_version = ?1, updated_at = ?2 WHERE id = ?3")
        .bind(next_version)
        .bind(&now)
        .bind(asset_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    get_version(pool, asset_id, next_version).await
}

/// Records a version's source file path once it has been written to
/// disk. Split out from [`add_version`] because the path is built from
/// the version number `add_version` itself allocates - see
/// `docs::store::source_path`.
pub async fn set_version_source_path(
    pool: &SqlitePool,
    asset_id: &str,
    version: i64,
    source_path: &str,
) -> DbResult<AssetVersionRecord> {
    let result = sqlx::query(
        "UPDATE asset_versions SET source_path = ?1 WHERE asset_id = ?2 AND version = ?3",
    )
    .bind(source_path)
    .bind(asset_id)
    .bind(version)
    .execute(pool)
    .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    get_version(pool, asset_id, version).await
}

/// Records the outcome of rendering a version: `ready` with its output
/// path and preview count, or `failed` with the error message. The
/// source stays on disk (and `source_path` unchanged) either way, so a
/// failed render can still be inspected and fixed.
pub async fn set_version_result(
    pool: &SqlitePool,
    asset_id: &str,
    version: i64,
    status: &str,
    output_path: Option<&str>,
    preview_count: i64,
    error: Option<&str>,
) -> DbResult<AssetVersionRecord> {
    let result = sqlx::query(
        "UPDATE asset_versions
         SET status = ?1, output_path = ?2, preview_count = ?3, error = ?4
         WHERE asset_id = ?5 AND version = ?6",
    )
    .bind(status)
    .bind(output_path)
    .bind(preview_count)
    .bind(error)
    .bind(asset_id)
    .bind(version)
    .execute(pool)
    .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    get_version(pool, asset_id, version).await
}

pub async fn get_version(
    pool: &SqlitePool,
    asset_id: &str,
    version: i64,
) -> DbResult<AssetVersionRecord> {
    let row = sqlx::query("SELECT * FROM asset_versions WHERE asset_id = ?1 AND version = ?2")
        .bind(asset_id)
        .bind(version)
        .fetch_optional(pool)
        .await?;
    let row = row.ok_or(DbError::NotFound)?;
    version_from_row(row).map_err(DbError::from)
}

/// Marks every version still `rendering` as `failed` with `message`. Meant
/// to run once at startup: a version left `rendering` there belongs to a
/// background render (currently only LaTeX's) whose task is gone because
/// the process crashed or was killed mid-compile, so nothing will ever
/// move it past that status on its own.
pub async fn fail_interrupted_versions(pool: &SqlitePool, message: &str) -> DbResult<u64> {
    let result = sqlx::query(
        "UPDATE asset_versions SET status = 'failed', error = ?1 WHERE status = 'rendering'",
    )
    .bind(message)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

pub async fn list_versions(pool: &SqlitePool, asset_id: &str) -> DbResult<Vec<AssetVersionRecord>> {
    let rows =
        sqlx::query("SELECT * FROM asset_versions WHERE asset_id = ?1 ORDER BY version DESC")
            .bind(asset_id)
            .fetch_all(pool)
            .await?;
    rows.into_iter()
        .map(|r| version_from_row(r).map_err(DbError::from))
        .collect()
}

/// Links a version to the assistant message that produced it. Recipes
/// create a document asset before the assistant message exists (the
/// message is only persisted once the whole recipe run has finished), so
/// linking happens as this separate step right after persisting it,
/// rather than at [`add_version`] time.
pub async fn set_version_message(
    pool: &SqlitePool,
    asset_id: &str,
    version: i64,
    message_id: &str,
) -> DbResult<AssetVersionRecord> {
    let result = sqlx::query(
        "UPDATE asset_versions SET created_by_message_id = ?1 WHERE asset_id = ?2 AND version = ?3",
    )
    .bind(message_id)
    .bind(asset_id)
    .bind(version)
    .execute(pool)
    .await?;
    if result.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    get_version(pool, asset_id, version).await
}

/// A version together with its asset's `kind`/`title`, enough to build
/// one chat message's `assets` entry without a second lookup.
#[derive(Debug, Clone)]
pub struct AssetVersionWithAsset {
    pub version: AssetVersionRecord,
    pub kind: String,
    pub title: String,
}

/// Every asset version created by any of `message_ids`, joined with its
/// asset's `kind`/`title`. One query for a whole message list rather
/// than one per message.
pub async fn list_versions_for_messages(
    pool: &SqlitePool,
    message_ids: &[String],
) -> DbResult<Vec<AssetVersionWithAsset>> {
    if message_ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = message_ids
        .iter()
        .map(|_| "?")
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT av.*, a.kind AS asset_kind, a.title AS asset_title
         FROM asset_versions av
         JOIN assets a ON a.id = av.asset_id
         WHERE av.created_by_message_id IN ({placeholders})
         ORDER BY av.created_at ASC"
    );
    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
    for id in message_ids {
        query = query.bind(id);
    }
    let rows = query.fetch_all(pool).await?;
    rows.into_iter()
        .map(|row| {
            let kind: String = row.try_get("asset_kind")?;
            let title: String = row.try_get("asset_title")?;
            let version = version_from_row(row)?;
            Ok(AssetVersionWithAsset {
                version,
                kind,
                title,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map_err(DbError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{init_test_pool, projects};

    async fn project(pool: &SqlitePool) -> String {
        projects::create(pool, "p", "research", None, None, None)
            .await
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn create_starts_at_version_zero() {
        let pool = init_test_pool().await;
        let project_id = project(&pool).await;
        let asset = create(&pool, &project_id, "typst", "Bericht")
            .await
            .unwrap();
        assert_eq!(asset.current_version, 0);
        assert_eq!(asset.kind, "typst");
    }

    #[tokio::test]
    async fn add_version_allocates_sequential_versions_and_bumps_current() {
        let pool = init_test_pool().await;
        let project_id = project(&pool).await;
        let asset = create(&pool, &project_id, "typst", "Bericht")
            .await
            .unwrap();

        let v1 = add_version(&pool, &asset.id, Some("v1/source.typ"), None, None)
            .await
            .unwrap();
        assert_eq!(v1.version, 1);
        assert_eq!(v1.status, "rendering");

        let v2 = add_version(
            &pool,
            &asset.id,
            Some("v2/source.typ"),
            Some("Korrektur"),
            None,
        )
        .await
        .unwrap();
        assert_eq!(v2.version, 2);
        assert_eq!(v2.note.as_deref(), Some("Korrektur"));

        let reloaded = get(&pool, &asset.id).await.unwrap();
        assert_eq!(reloaded.current_version, 2);

        let versions = list_versions(&pool, &asset.id).await.unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].version, 2);
    }

    #[tokio::test]
    async fn set_version_result_records_ready_or_failed() {
        let pool = init_test_pool().await;
        let project_id = project(&pool).await;
        let asset = create(&pool, &project_id, "typst", "Bericht")
            .await
            .unwrap();
        add_version(&pool, &asset.id, Some("v1/source.typ"), None, None)
            .await
            .unwrap();

        let ready =
            set_version_result(&pool, &asset.id, 1, "ready", Some("v1/output.pdf"), 2, None)
                .await
                .unwrap();
        assert_eq!(ready.status, "ready");
        assert_eq!(ready.output_path.as_deref(), Some("v1/output.pdf"));
        assert_eq!(ready.preview_count, 2);

        let failed = set_version_result(
            &pool,
            &asset.id,
            1,
            "failed",
            None,
            0,
            Some("Typst-Fehler: Zeile 3"),
        )
        .await
        .unwrap();
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.error.as_deref(), Some("Typst-Fehler: Zeile 3"));
    }

    #[tokio::test]
    async fn fail_interrupted_versions_only_touches_rendering_rows() {
        let pool = init_test_pool().await;
        let project_id = project(&pool).await;
        let asset = create(&pool, &project_id, "latex", "Bericht")
            .await
            .unwrap();
        add_version(&pool, &asset.id, Some("v1/source.tex"), None, None)
            .await
            .unwrap();
        add_version(&pool, &asset.id, Some("v2/source.tex"), None, None)
            .await
            .unwrap();
        set_version_result(&pool, &asset.id, 2, "ready", Some("v2/output.pdf"), 0, None)
            .await
            .unwrap();

        let affected = fail_interrupted_versions(&pool, "unterbrochen")
            .await
            .unwrap();
        assert_eq!(affected, 1);

        let v1 = get_version(&pool, &asset.id, 1).await.unwrap();
        assert_eq!(v1.status, "failed");
        assert_eq!(v1.error.as_deref(), Some("unterbrochen"));

        let v2 = get_version(&pool, &asset.id, 2).await.unwrap();
        assert_eq!(v2.status, "ready");
    }

    #[tokio::test]
    async fn deleting_an_asset_cascades_to_its_versions() {
        let pool = init_test_pool().await;
        let project_id = project(&pool).await;
        let asset = create(&pool, &project_id, "typst", "Bericht")
            .await
            .unwrap();
        add_version(&pool, &asset.id, Some("v1/source.typ"), None, None)
            .await
            .unwrap();

        delete(&pool, &asset.id).await.unwrap();

        assert!(matches!(
            get(&pool, &asset.id).await,
            Err(DbError::NotFound)
        ));
        assert!(list_versions(&pool, &asset.id).await.unwrap().is_empty());
    }
}
