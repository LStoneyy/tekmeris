//! Plain, testable helpers for wiring the embedded core into the Tauri
//! process. Kept free of any Tauri or Tokio types so they can be unit
//! tested without spinning up a window or a listener.

use std::net::SocketAddr;
use std::path::PathBuf;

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

/// Builds the core `Config` for a single run of the embedded server.
pub fn build_core_config(data_dir: PathBuf, bind: SocketAddr, token: String) -> Config {
    Config {
        data_dir,
        bind,
        token: Some(token),
        cors_origins: app_cors_origins(),
        local_models: true,
        // No `TEKMERIS_TECTONIC`/`TEKMERIS_OFFICECLI` wiring for the
        // embedded app yet; both fall back to searching the process
        // `PATH`.
        tectonic_program: None,
        officecli_program: None,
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
