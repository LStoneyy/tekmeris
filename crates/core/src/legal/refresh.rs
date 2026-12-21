//! Keeps imported laws up to date: refetches every `law` source whose
//! `checked_at` is older than `max_age` and, only when the upstream
//! `build_date` actually changed, replaces its chunks.

use std::time::Duration;

use crate::db::sources::{self, SourceRecord};
use crate::db::{now_rfc3339, DbError};
use crate::state::AppState;

use super::import::{import_law, law_meta, ImportLawError, LawMeta};
use super::provider::FetchLawError;

/// How old a law source's `checked_at` must be before it is due for a
/// refresh.
pub const DEFAULT_REFRESH_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How often the background task runs a refresh pass.
pub const DEFAULT_REFRESH_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RefreshSummary {
    pub checked: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub failed: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum RefreshLawError {
    #[error("diese Quelle ist kein importiertes Gesetz")]
    NotALawSource,
    #[error(transparent)]
    Fetch(#[from] FetchLawError),
    #[error(transparent)]
    Import(#[from] ImportLawError),
    #[error(transparent)]
    Db(#[from] DbError),
}

fn age(timestamp: &str) -> Option<Duration> {
    let then = chrono::DateTime::parse_from_rfc3339(timestamp).ok()?;
    let now = chrono::Utc::now();
    (now - then.with_timezone(&chrono::Utc)).to_std().ok()
}

fn meta_json(meta: &LawMeta) -> Result<String, serde_json::Error> {
    serde_json::to_string(&serde_json::json!({ "law": meta }))
}

/// Refetches `source` (which must be a `law` source) unconditionally,
/// bumping `checked_at` when the upstream `build_date` is unchanged, or
/// replacing its chunks via [`import_law`] when it changed. Used both by
/// the periodic [`refresh_due_laws`] pass and the manual
/// `POST /sources/{id}/refresh-law` endpoint.
pub async fn refresh_one(
    state: &AppState,
    source: &SourceRecord,
) -> Result<SourceRecord, RefreshLawError> {
    let meta = law_meta(source).ok_or(RefreshLawError::NotALawSource)?;
    let doc = state.laws.fetch(&meta.slug).await?;

    if doc.build_date == meta.build_date {
        let mut meta = meta;
        meta.checked_at = now_rfc3339();
        let json = meta_json(&meta).unwrap_or_default();
        sources::set_meta(&state.pool, &source.id, &json).await?;
        Ok(sources::get(&state.pool, &source.id).await?)
    } else {
        let (record, _, _) = import_law(state, &source.project_id, &doc).await?;
        Ok(record)
    }
}

/// Refetches every `law` source whose `checked_at` is at least `max_age`
/// old. A law whose `build_date` is unchanged only gets `checked_at`
/// bumped; one whose `build_date` changed gets its chunks replaced via
/// [`import_law`] (which only touches chunks after a successful fetch and
/// parse, so a failed refresh always leaves the previous content in
/// place). Never panics: a single source's failure is logged and counted,
/// the rest of the pass continues.
pub async fn refresh_due_laws(state: &AppState, max_age: Duration) -> RefreshSummary {
    let mut summary = RefreshSummary::default();
    let law_sources = match sources::list_by_kind(&state.pool, "law").await {
        Ok(s) => s,
        Err(err) => {
            tracing::error!(error = %err, "failed to list law sources for refresh");
            return summary;
        }
    };

    for source in law_sources {
        let Some(meta) = law_meta(&source) else {
            continue;
        };
        let is_due = age(&meta.checked_at).is_none_or(|a| a >= max_age);
        if !is_due {
            continue;
        }
        summary.checked += 1;
        let build_date_before = meta.build_date.clone();

        match refresh_one(state, &source).await {
            Ok(updated) => {
                let changed = super::import::law_meta(&updated)
                    .is_some_and(|m| m.build_date != build_date_before);
                if changed {
                    summary.updated += 1;
                } else {
                    summary.unchanged += 1;
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, slug = %meta.slug, source_id = %source.id, "failed to refresh a law");
                summary.failed += 1;
            }
        }
    }

    summary
}

/// Runs [`refresh_due_laws`] immediately, then again every `interval`,
/// forever. Meant to be spawned once at startup
/// (`tokio::spawn(spawn_periodic_refresh(state, ...))`); `max_age` and
/// `interval` are arguments rather than hard-coded so tests can use a
/// short interval instead of waiting a real day.
pub async fn spawn_periodic_refresh(state: AppState, max_age: Duration, interval: Duration) {
    loop {
        let summary = refresh_due_laws(&state, max_age).await;
        if summary.checked > 0 {
            tracing::info!(
                checked = summary.checked,
                updated = summary.updated,
                unchanged = summary.unchanged,
                failed = summary.failed,
                "law refresh pass finished"
            );
        }
        tokio::time::sleep(interval).await;
    }
}
