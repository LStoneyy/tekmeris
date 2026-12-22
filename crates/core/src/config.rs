use std::net::SocketAddr;
use std::path::PathBuf;

/// Runtime configuration for the core. The core never reads the environment
/// or config files itself; the embedding binary (server, Tauri app, tests)
/// builds this value and hands it over.
#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub bind: SocketAddr,
    pub token: Option<String>,
    /// Origins allowed to make cross-origin requests (e.g. the Tauri
    /// webview origin, which differs from `127.0.0.1:<port>`). Empty by
    /// default, which means no CORS layer is added and behaviour is
    /// unchanged from before CORS support existed.
    pub cors_origins: Vec<String>,
    /// Whether the embedding model and the reranker are loaded (and, on
    /// first use, downloaded). Off means search works on full text only.
    pub local_models: bool,
    /// Explicit path to the `tectonic` binary (from `TEKMERIS_TECTONIC`),
    /// used for LaTeX asset rendering. `None` falls back to searching the
    /// server process's `PATH` for `tectonic` at startup.
    pub tectonic_program: Option<PathBuf>,
    /// Explicit path to the `officecli` binary (from `TEKMERIS_OFFICECLI`),
    /// used for `.pptx` slide deck rendering. `None` falls back to
    /// searching the server process's `PATH` for `officecli` at startup.
    pub officecli_program: Option<PathBuf>,
    /// Alternate base URL for the law database (from `TEKMERIS_LAW_BASE_URL`),
    /// used to point `GiiLawProvider` at a local stand-in in tests. `None`
    /// falls back to `legal::provider::DEFAULT_BASE_URL`.
    pub law_base_url: Option<String>,
}

impl Config {
    pub fn db_dir(&self) -> PathBuf {
        self.data_dir.join("db")
    }

    pub fn db_path(&self) -> PathBuf {
        self.db_dir().join("tekmeris.sqlite")
    }

    pub fn files_dir(&self) -> PathBuf {
        self.data_dir.join("files")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_db_and_files_paths_from_data_dir() {
        let cfg = Config {
            data_dir: PathBuf::from("/tmp/tekmeris-data"),
            bind: "127.0.0.1:8080".parse().unwrap(),
            token: None,
            cors_origins: Vec::new(),
            local_models: true,
            tectonic_program: None,
            officecli_program: None,
            law_base_url: None,
        };
        assert_eq!(
            cfg.db_path(),
            PathBuf::from("/tmp/tekmeris-data/db/tekmeris.sqlite")
        );
        assert_eq!(cfg.files_dir(), PathBuf::from("/tmp/tekmeris-data/files"));
    }
}
