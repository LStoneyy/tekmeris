pub mod assets;
pub mod cards;
pub mod chats;
pub mod messages;
pub mod models;
pub mod notes;
pub mod projects;
pub mod providers;
pub mod quizzes;
pub mod settings;
pub mod sources;
pub mod tool_runs;

use std::str::FromStr;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;

use crate::config::Config;

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// Creates the data directories, opens the SQLite pool (WAL, foreign keys
/// on) and runs pending migrations.
///
/// Capped at a single connection on purpose: SQLite only ever allows one
/// writer at a time, and two pooled connections both running a plain
/// (deferred) transaction can each acquire a read lock and then fail to
/// upgrade to a write lock, which SQLite reports as "database is locked"
/// (`SQLITE_BUSY`) *immediately*, without honouring `busy_timeout` - this
/// is a lock-upgrade conflict, not a plain busy wait, so the timeout never
/// gets a chance to retry it. Concurrent ingests of several sources used
/// to hit exactly that and leave a source stuck in `processing` forever
/// (the error was real, just silently dropped - see `ingest_source`'s
/// `catch_unwind`-wrapped caller). Routing every query through one
/// connection serialises access at the pool level instead, which avoids
/// the conflict entirely; WAL still lets any readers outside this pool
/// (there are none today) proceed without blocking on it.
pub async fn init_pool(config: &Config) -> anyhow::Result<SqlitePool> {
    std::fs::create_dir_all(config.db_dir())?;
    std::fs::create_dir_all(config.files_dir())?;

    let options =
        SqliteConnectOptions::from_str(&format!("sqlite://{}", config.db_path().display()))?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

#[cfg(test)]
pub async fn init_test_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .unwrap()
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    pool
}

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("not found")]
    NotFound,
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
}

pub type DbResult<T> = Result<T, DbError>;
