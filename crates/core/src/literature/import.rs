//! Turns a [`LitRecord`] hit into a project `Source`: re-uses an existing
//! source for the same DOI, otherwise downloads the open-access PDF (when
//! asked for and one can be found) or falls back to a reference-only
//! entry with the abstract as its one chunk.

use serde_json::json;

use crate::db::sources::{self, SourceRecord};
use crate::sources::chunking::ChunkDraft;
use crate::state::AppState;
use crate::web::fetch::{download_pdf, FetchError, FetchOptions};

use super::types::{normalize_doi, LitAuthor, LitRecord};
use super::unpaywall;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("Datenbankfehler: {0}")]
    Db(#[from] crate::db::DbError),
    #[error("Dateisystemfehler: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Fetch(#[from] FetchError),
    #[error("die heruntergeladene Datei war kein PDF")]
    NotPdf,
}

fn authors_to_json(authors: &[LitAuthor]) -> String {
    let value: Vec<serde_json::Value> = authors
        .iter()
        .map(|a| json!({ "family": a.family, "given": a.given }))
        .collect();
    serde_json::to_string(&value).unwrap_or_else(|_| "[]".to_string())
}

fn build_meta(record: &LitRecord, reference_only: bool) -> String {
    json!({
        "literature": record,
        "reference_only": reference_only,
    })
    .to_string()
}

/// Imports `record` into `project_id` using the production fetch
/// options (the SSRF guard applies in full). See
/// `import_record_with_options` for the test seam.
pub async fn import_record(
    state: &AppState,
    project_id: &str,
    record: &LitRecord,
    fetch_pdf: bool,
) -> Result<SourceRecord, ImportError> {
    import_record_with_options(
        state,
        project_id,
        record,
        fetch_pdf,
        &FetchOptions::default(),
    )
    .await
}

/// Same as `import_record`, but with the PDF download's `FetchOptions`
/// passed in explicitly, so tests can set `allow_private` to reach a
/// local wiremock server the way `web_test.rs` does for web sources.
/// Production code must always go through `import_record`, which keeps
/// the real SSRF guard.
pub async fn import_record_with_options(
    state: &AppState,
    project_id: &str,
    record: &LitRecord,
    fetch_pdf: bool,
    opts: &FetchOptions,
) -> Result<SourceRecord, ImportError> {
    let doi_norm = record
        .doi
        .as_deref()
        .map(normalize_doi)
        .filter(|d| !d.is_empty());

    if let Some(doi) = &doi_norm {
        if let Some(existing) = sources::find_source_by_doi(&state.pool, project_id, doi).await? {
            return Ok(existing);
        }
    }

    let pdf_url = if fetch_pdf {
        resolve_pdf_url(state, record, doi_norm.as_deref()).await
    } else {
        None
    };

    match pdf_url {
        Some(pdf_url) => {
            import_with_pdf(
                state,
                project_id,
                record,
                doi_norm.as_deref(),
                &pdf_url,
                opts,
            )
            .await
        }
        None => import_reference_only(state, project_id, record, doi_norm.as_deref()).await,
    }
}

/// The record's own `oa_pdf_url` wins when present; otherwise, if a
/// contact email is configured, Unpaywall gets a chance (it refuses
/// anonymous requests, so this step is skipped entirely without one).
async fn resolve_pdf_url(
    state: &AppState,
    record: &LitRecord,
    doi: Option<&str>,
) -> Option<String> {
    if let Some(url) = &record.oa_pdf_url {
        return Some(url.clone());
    }
    let doi = doi?;
    let settings = super::load_settings(&state.pool).await;
    let email = settings.contact_email?;
    let base_urls = super::base_urls_for(state);
    let http = super::build_http_client();
    unpaywall::lookup(&http, &base_urls.unpaywall, doi, &email)
        .await
        .ok()
        .flatten()
}

async fn import_with_pdf(
    state: &AppState,
    project_id: &str,
    record: &LitRecord,
    doi: Option<&str>,
    pdf_url: &str,
    opts: &FetchOptions,
) -> Result<SourceRecord, ImportError> {
    let (bytes, _final_url) = download_pdf(pdf_url, opts).await?;
    if !bytes.starts_with(b"%PDF-") {
        return Err(ImportError::NotPdf);
    }

    let authors_json = authors_to_json(&record.authors);
    let source = sources::create_bibliographic(
        &state.pool,
        project_id,
        "pdf",
        &record.title,
        Some(&authors_json),
        record.year.map(|y| y as i64),
        doi,
        record.url.as_deref(),
    )
    .await?;
    sources::set_meta(&state.pool, &source.id, &build_meta(record, false)).await?;

    let rel_path = format!("{project_id}/sources/{}.pdf", source.id);
    let abs_path = state.files_dir.join(&rel_path);
    if let Some(parent) = abs_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&abs_path, &bytes).await?;
    sources::set_file_path(&state.pool, &source.id, &rel_path).await?;

    crate::sources::service::spawn_ingest(state.clone(), source.id.clone());

    Ok(sources::get(&state.pool, &source.id).await?)
}

async fn import_reference_only(
    state: &AppState,
    project_id: &str,
    record: &LitRecord,
    doi: Option<&str>,
) -> Result<SourceRecord, ImportError> {
    let authors_json = authors_to_json(&record.authors);
    let url = record
        .url
        .clone()
        .or_else(|| doi.map(|d| format!("https://doi.org/{d}")));

    let source = sources::create_bibliographic(
        &state.pool,
        project_id,
        "web",
        &record.title,
        Some(&authors_json),
        record.year.map(|y| y as i64),
        doi,
        url.as_deref(),
    )
    .await?;
    sources::set_meta(&state.pool, &source.id, &build_meta(record, true)).await?;

    let text = record
        .abstract_text
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| record.title.clone());
    let draft = ChunkDraft {
        ordinal: 0,
        text: text.clone(),
        page_from: None,
        page_to: None,
        section: None,
        token_count: text.split_whitespace().count() as i64,
    };
    sources::replace_chunks(&state.pool, &source.id, std::slice::from_ref(&draft)).await?;

    if let Err(err) = state.indexer.index_source(&state.pool, &source.id).await {
        tracing::warn!(error = %err, source_id = %source.id, "chunk indexer failed for literature import");
    }
    sources::set_status(&state.pool, &source.id, "ready", None).await?;

    Ok(sources::get(&state.pool, &source.id).await?)
}
