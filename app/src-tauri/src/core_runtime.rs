//! Plain, testable helpers for wiring the embedded core into the Tauri
//! process. Kept free of any Tauri or Tokio types so they can be unit
//! tested without spinning up a window or a listener.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use rand::Rng;
use tekmeris_core::Config;

/// Origins the embedded core should answer CORS preflights for: the
/// webview origin on macOS, the one on Windows, and the Vite dev server
/// used by `tauri dev`.
pub fn app_cors_origins() -> Vec<String> {
    vec![
        "tauri://localhost".to_string(),
        "http://tauri.localhost".to_string(),
        "http://localhost:5173".to_string(),
    ]
}

/// Generates a fresh per-run bearer token: 32 random bytes, hex-encoded.
pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Resolves the data directory the core should use: the
/// `TEKMERIS_DATA_DIR` override when set and non-empty (used by tests and
/// the smoke check), otherwise the platform app data directory Tauri
/// hands in.
pub fn resolve_data_dir(app_data_dir: PathBuf, env_override: Option<String>) -> PathBuf {
    match env_override {
        Some(dir) if !dir.trim().is_empty() => PathBuf::from(dir),
        _ => app_data_dir,
    }
}

/// Resolves an external tool bundled as a Tauri `externalBin` sidecar:
/// Tauri places those next to the running executable, stripped of their
/// target-triple suffix (e.g. `binaries/tectonic-aarch64-apple-darwin`
/// becomes `tectonic` beside the app binary). Returns `None` when `dir`
/// doesn't contain a non-empty regular file with that name, leaving the
/// caller to fall back to searching `PATH`. A 0-byte file is the
/// placeholder `build.rs` writes for development builds, not a real
/// binary, so it must not be returned either.
pub fn resolve_bundled_tool(dir: &Path, name: &str) -> Option<PathBuf> {
    let candidate = dir.join(name);
    let len = std::fs::metadata(&candidate).ok().map(|m| m.len());
    (candidate.is_file() && len.is_some_and(|len| len > 0)).then_some(candidate)
}

/// Builds the core `Config` for a single run of the embedded server.
pub fn build_core_config(data_dir: PathBuf, bind: SocketAddr, token: String) -> Config {
    // Tauri's `externalBin` places `tectonic`/`officecli` next to the app
    // executable; fall back to `None` (searching `PATH`) when they're not
    // there, e.g. in a dev build without `scripts/fetch-tools.sh`.
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let (tectonic_program, officecli_program) = match &exe_dir {
        Some(dir) => (
            resolve_bundled_tool(dir, "tectonic"),
            resolve_bundled_tool(dir, "officecli"),
        ),
        None => (None, None),
    };

    Config {
        data_dir,
        bind,
        token: Some(token),
        cors_origins: app_cors_origins(),
        local_models: true,
        tectonic_program,
        officecli_program,
        law_base_url: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_tokens_are_64_hex_characters() {
        let token = generate_token();
        assert_eq!(token.len(), 64);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn two_generated_tokens_differ() {
        assert_ne!(generate_token(), generate_token());
    }

    #[test]
    fn env_override_wins_when_set_and_non_empty() {
        let resolved = resolve_data_dir(
            PathBuf::from("/app-data"),
            Some("/tmp/override".to_string()),
        );
        assert_eq!(resolved, PathBuf::from("/tmp/override"));
    }

    #[test]
    fn blank_env_override_falls_back_to_app_data_dir() {
        let resolved = resolve_data_dir(PathBuf::from("/app-data"), Some("   ".to_string()));
        assert_eq!(resolved, PathBuf::from("/app-data"));
    }

    #[test]
    fn missing_env_override_falls_back_to_app_data_dir() {
        let resolved = resolve_data_dir(PathBuf::from("/app-data"), None);
        assert_eq!(resolved, PathBuf::from("/app-data"));
    }

    #[test]
    fn resolve_bundled_tool_finds_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("tectonic"), b"#!/bin/sh\necho tectonic\n").unwrap();
        assert_eq!(
            resolve_bundled_tool(dir.path(), "tectonic"),
            Some(dir.path().join("tectonic"))
        );
    }

    #[test]
    fn resolve_bundled_tool_returns_none_for_an_empty_placeholder_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("tectonic"), []).unwrap();
        assert_eq!(resolve_bundled_tool(dir.path(), "tectonic"), None);
    }

    #[test]
    fn resolve_bundled_tool_returns_none_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(resolve_bundled_tool(dir.path(), "officecli"), None);
    }

    #[test]
    fn resolve_bundled_tool_returns_none_for_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("officecli")).unwrap();
        assert_eq!(resolve_bundled_tool(dir.path(), "officecli"), None);
    }

    #[test]
    fn built_config_carries_the_token_and_the_app_cors_origins() {
        let cfg = build_core_config(
            PathBuf::from("/data"),
            "127.0.0.1:0".parse().unwrap(),
            "abc123".to_string(),
        );
        assert_eq!(cfg.data_dir, PathBuf::from("/data"));
        assert_eq!(cfg.token.as_deref(), Some("abc123"));
        assert_eq!(cfg.cors_origins, app_cors_origins());
    }
}
