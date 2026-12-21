//! Zotero integration: searching and importing items from either the
//! Zotero desktop app's local API or the hosted web API, as whichever
//! `zotero.mode` is configured.

pub mod client;
pub mod import;
pub mod types;

pub use client::{
    LocalZotero, WebZotero, ZoteroClient, ZoteroError, DEFAULT_LOCAL_BASE, DEFAULT_WEB_BASE,
};
pub use import::{import_items, ImportOutcome};
pub use types::{ZoteroCreator, ZoteroItem, ZoteroStatus};

use std::sync::Arc;

use sqlx::SqlitePool;

use crate::db::settings;
use crate::state::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZoteroMode {
    #[default]
    None,
    Local,
    Web,
}

impl ZoteroMode {
    fn from_str(s: &str) -> Self {
        match s {
            "local" => ZoteroMode::Local,
            "web" => ZoteroMode::Web,
            _ => ZoteroMode::None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ZoteroSettings {
    pub mode: ZoteroMode,
    pub local_url: Option<String>,
    pub user_id: Option<String>,
    pub api_key: Option<String>,
}

fn setting_str(
    all: &std::collections::BTreeMap<String, serde_json::Value>,
    key: &str,
) -> Option<String> {
    all.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub async fn load_settings(pool: &SqlitePool) -> ZoteroSettings {
    let all = settings::get_all(pool).await.unwrap_or_default();
    let mode = setting_str(&all, "zotero.mode")
        .map(|m| ZoteroMode::from_str(&m))
        .unwrap_or_default();
    ZoteroSettings {
        mode,
        local_url: setting_str(&all, "zotero.local_url"),
        user_id: setting_str(&all, "zotero.user_id"),
        api_key: setting_str(&all, "zotero.web_api_key"),
    }
}

/// Builds the configured `ZoteroClient`, or `None` when `zotero.mode` is
/// `none` (the default) or the web mode is missing its credentials. A
/// test's `zotero_override` always wins, regardless of settings.
pub async fn client_from_settings(state: &AppState) -> Option<Arc<dyn ZoteroClient>> {
    if let Some(client) = &state.zotero_override {
        return Some(client.clone());
    }
    let settings = load_settings(&state.pool).await;
    match settings.mode {
        ZoteroMode::None => None,
        ZoteroMode::Local => {
            let base = settings
                .local_url
                .unwrap_or_else(|| DEFAULT_LOCAL_BASE.to_string());
            Some(Arc::new(LocalZotero::new(base)))
        }
        ZoteroMode::Web => {
            let user_id = settings.user_id?;
            let api_key = settings.api_key?;
            Some(Arc::new(WebZotero::new(DEFAULT_WEB_BASE, user_id, api_key)))
        }
    }
}
