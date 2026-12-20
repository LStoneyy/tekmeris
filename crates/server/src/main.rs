mod config;

use std::io;
use std::path::Path;

use tekmeris_core::db::new_id;
use tracing_subscriber::EnvFilter;

/// Token file name inside the data directory, used when no
/// `TEKMERIS_TOKEN` is configured.
const TOKEN_FILE_NAME: &str = "access-token";

/// Resolves the access token to use when none is configured: reuses the
/// token already on disk if present, otherwise generates one and persists
/// it so restarts keep working with the same value. Never logs or returns
/// the token through anything other than the `String` result.
fn ensure_token(data_dir: &Path) -> io::Result<String> {
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(TOKEN_FILE_NAME);

    match std::fs::read_to_string(&path) {
        Ok(existing) => {
            let trimmed = existing.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    let token = new_id();
    write_token_file(&path, &token)?;
    Ok(token)
}

#[cfg(unix)]
fn write_token_file(path: &Path, token: &str) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(token.as_bytes())
}

#[cfg(not(unix))]
fn write_token_file(path: &Path, token: &str) -> io::Result<()> {
    std::fs::write(path, token)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let mut cfg = config::load_config(|key| std::env::var(key).ok())?;

    if cfg.token.is_none() {
        let generated = ensure_token(&cfg.data_dir)?;
        let token_path = cfg.data_dir.join(TOKEN_FILE_NAME);
        tracing::warn!(
            token_path = %token_path.display(),
            "no TEKMERIS_TOKEN configured; using the generated token stored at this path"
        );
        cfg.token = Some(generated);
    }

    let listener = tokio::net::TcpListener::bind(cfg.bind).await?;
    let local_addr = listener.local_addr()?;

    let state = tekmeris_core::build_state(&cfg).await?;
    let app = tekmeris_core::api::router(state);

    tracing::info!(address = %local_addr, "tekmeris listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install SIGINT handler");
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{signal, SignalKind};
        signal(SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("shutdown signal received, draining in-flight requests");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_a_token_file_when_none_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let token = ensure_token(tmp.path()).unwrap();
        assert!(!token.is_empty());
        assert!(tmp.path().join(TOKEN_FILE_NAME).is_file());
    }

    #[test]
    fn reuses_the_existing_token_on_a_later_call() {
        let tmp = tempfile::tempdir().unwrap();
        let first = ensure_token(tmp.path()).unwrap();
        let second = ensure_token(tmp.path()).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn creates_the_data_dir_if_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("nested").join("data");
        let token = ensure_token(&data_dir).unwrap();
        assert!(!token.is_empty());
        assert!(data_dir.join(TOKEN_FILE_NAME).is_file());
    }

    #[cfg(unix)]
    #[test]
    fn token_file_is_only_readable_by_its_owner() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        ensure_token(tmp.path()).unwrap();
        let meta = std::fs::metadata(tmp.path().join(TOKEN_FILE_NAME)).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }
}
