use std::net::SocketAddr;
use std::path::PathBuf;

use serde::Deserialize;
use tekmeris_core::Config;

const DEFAULT_DATA_DIR: &str = "./data";
const DEFAULT_BIND: &str = "127.0.0.1:8080";

#[derive(Debug, Default, Deserialize)]
struct FileConfig {
    data_dir: Option<PathBuf>,
    bind: Option<String>,
    token: Option<String>,
}

/// Loads the server configuration: an optional TOML file provides defaults,
/// ENV variables (looked up through `env`, so tests never touch the real
/// process environment) take precedence over the file, and both fall back
/// to hard defaults. The config file path is `TEKMERIS_CONFIG` if set,
/// otherwise `<data_dir>/config.toml` (using the ENV/default data dir) if
/// that file exists.
pub fn load_config(env: impl Fn(&str) -> Option<String>) -> anyhow::Result<Config> {
    let env_data_dir = env("TEKMERIS_DATA_DIR").map(PathBuf::from);
    let lookup_data_dir = env_data_dir
        .clone()
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DATA_DIR));

    let config_path = env("TEKMERIS_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| lookup_data_dir.join("config.toml"));

    let file_config = if config_path.is_file() {
        let text = std::fs::read_to_string(&config_path)?;
        toml::from_str::<FileConfig>(&text)?
    } else {
        FileConfig::default()
    };

    let data_dir = env_data_dir
        .or(file_config.data_dir)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DATA_DIR));

    let bind_str = env("TEKMERIS_BIND")
        .or(file_config.bind)
        .unwrap_or_else(|| DEFAULT_BIND.to_string());
    let bind: SocketAddr = bind_str
        .parse()
        .map_err(|e| anyhow::anyhow!("invalid bind address '{bind_str}': {e}"))?;

    let token = env("TEKMERIS_TOKEN").or(file_config.token);

    let cors_origins = env("TEKMERIS_CORS_ORIGINS")
        .map(|raw| parse_cors_origins(&raw))
        .unwrap_or_default();

    let local_models = env("TEKMERIS_LOCAL_MODELS")
        .map(|raw| !is_off(&raw))
        .unwrap_or(true);

    let tectonic_program = env("TEKMERIS_TECTONIC").map(PathBuf::from);
    let officecli_program = env("TEKMERIS_OFFICECLI").map(PathBuf::from);
    let law_base_url = env("TEKMERIS_LAW_BASE_URL");

    Ok(Config {
        data_dir,
        bind,
        token,
        cors_origins,
        local_models,
        tectonic_program,
        officecli_program,
        law_base_url,
    })
}

fn is_off(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "0" | "off" | "false" | "no"
    )
}

/// Parses a comma-separated list of origins, trimming whitespace and
/// dropping empty entries (e.g. from a trailing comma).
fn parse_cors_origins(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env_map(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key: &str| map.get(key).cloned()
    }

    #[test]
    fn falls_back_to_hard_defaults_when_nothing_is_set() {
        let cfg = load_config(env_map(&[])).unwrap();
        assert_eq!(cfg.data_dir, PathBuf::from(DEFAULT_DATA_DIR));
        assert_eq!(cfg.bind, DEFAULT_BIND.parse().unwrap());
        assert_eq!(cfg.token, None);
    }

    #[test]
    fn file_values_are_used_when_env_is_absent() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("config.toml"),
            "bind = \"127.0.0.1:9999\"\ntoken = \"file-token\"\n",
        )
        .unwrap();

        let data_dir = tmp.path().to_string_lossy().to_string();
        let cfg = load_config(env_map(&[("TEKMERIS_DATA_DIR", &data_dir)])).unwrap();

        assert_eq!(cfg.bind, "127.0.0.1:9999".parse().unwrap());
        assert_eq!(cfg.token.as_deref(), Some("file-token"));
        assert_eq!(cfg.data_dir, tmp.path());
    }

    #[test]
    fn env_overrides_file_values() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("config.toml"),
            "bind = \"127.0.0.1:9999\"\ntoken = \"file-token\"\n",
        )
        .unwrap();

        let data_dir = tmp.path().to_string_lossy().to_string();
        let cfg = load_config(env_map(&[
            ("TEKMERIS_DATA_DIR", &data_dir),
            ("TEKMERIS_BIND", "0.0.0.0:7000"),
            ("TEKMERIS_TOKEN", "env-token"),
        ]))
        .unwrap();

        assert_eq!(cfg.bind, "0.0.0.0:7000".parse().unwrap());
        assert_eq!(cfg.token.as_deref(), Some("env-token"));
    }

    #[test]
    fn explicit_config_path_is_honored_even_outside_data_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let config_file = tmp.path().join("somewhere-else.toml");
        std::fs::write(&config_file, "token = \"explicit-token\"\n").unwrap();

        let cfg = load_config(env_map(&[(
            "TEKMERIS_CONFIG",
            &config_file.to_string_lossy(),
        )]))
        .unwrap();

        assert_eq!(cfg.token.as_deref(), Some("explicit-token"));
        // data_dir keeps the hard default since neither ENV nor the file set it.
        assert_eq!(cfg.data_dir, PathBuf::from(DEFAULT_DATA_DIR));
    }

    #[test]
    fn missing_config_file_is_not_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_string_lossy().to_string();
        let cfg = load_config(env_map(&[("TEKMERIS_DATA_DIR", &data_dir)])).unwrap();
        assert_eq!(cfg.token, None);
    }

    #[test]
    fn local_models_are_on_unless_switched_off() {
        let cfg = load_config(|_| None).unwrap();
        assert!(cfg.local_models);
        for value in ["off", "0", "false", " No "] {
            let cfg =
                load_config(|key| (key == "TEKMERIS_LOCAL_MODELS").then(|| value.to_string()))
                    .unwrap();
            assert!(!cfg.local_models, "{value}");
        }
    }

    #[test]
    fn tectonic_program_defaults_to_none_and_is_set_from_env() {
        let cfg = load_config(env_map(&[])).unwrap();
        assert_eq!(cfg.tectonic_program, None);

        let cfg = load_config(env_map(&[("TEKMERIS_TECTONIC", "/opt/bin/tectonic")])).unwrap();
        assert_eq!(
            cfg.tectonic_program,
            Some(PathBuf::from("/opt/bin/tectonic"))
        );
    }

    #[test]
    fn law_base_url_defaults_to_none_and_is_set_from_env() {
        let cfg = load_config(env_map(&[])).unwrap();
        assert_eq!(cfg.law_base_url, None);

        let cfg = load_config(env_map(&[(
            "TEKMERIS_LAW_BASE_URL",
            "http://127.0.0.1:4455/gii",
        )]))
        .unwrap();
        assert_eq!(
            cfg.law_base_url,
            Some("http://127.0.0.1:4455/gii".to_string())
        );
    }

    #[test]
    fn officecli_program_defaults_to_none_and_is_set_from_env() {
        let cfg = load_config(env_map(&[])).unwrap();
        assert_eq!(cfg.officecli_program, None);

        let cfg = load_config(env_map(&[("TEKMERIS_OFFICECLI", "/opt/bin/officecli")])).unwrap();
        assert_eq!(
            cfg.officecli_program,
            Some(PathBuf::from("/opt/bin/officecli"))
        );
    }

    #[test]
    fn cors_origins_default_to_empty() {
        let cfg = load_config(env_map(&[])).unwrap();
        assert!(cfg.cors_origins.is_empty());
    }

    #[test]
    fn cors_origins_are_parsed_from_a_comma_separated_env_var() {
        let cfg = load_config(env_map(&[(
            "TEKMERIS_CORS_ORIGINS",
            "tauri://localhost, http://tauri.localhost,http://localhost:5173",
        )]))
        .unwrap();
        assert_eq!(
            cfg.cors_origins,
            vec![
                "tauri://localhost".to_string(),
                "http://tauri.localhost".to_string(),
                "http://localhost:5173".to_string(),
            ]
        );
    }
}
