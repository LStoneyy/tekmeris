//! Imports Zotero items as project sources: with their PDF attachment
//! when one exists and was asked for, otherwise as a reference-only
//! entry - exactly like `literature::import`, which this module reuses
//! for the de-duplication and `Source` creation.

use serde_json::json;

use crate::db::sources::{self, SourceRecord};
use crate::literature::types::normalize_doi;
use crate::sources::chunking::ChunkDraft;
use crate::state::AppState;

use super::client::ZoteroClient;
use super::types::ZoteroItem;

/// The result of importing one Zotero key. Kept as plain `SourceRecord`
/// (not directly `Serialize`); the API layer turns it into the same
/// JSON `Source` shape every other source route uses, via
/// `api::sources::to_response`.
#[derive(Debug)]
pub struct ImportOutcome {
    pub key: String,
    pub source: Option<SourceRecord>,
    pub error: Option<String>,
}

fn authors_to_json(item: &ZoteroItem) -> String {
    let record = item.to_lit_record();
    let value: Vec<serde_json::Value> = record
        .authors
        .iter()
        .map(|a| json!({ "family": a.family, "given": a.given }))
        .collect();
    serde_json::to_string(&value).unwrap_or_else(|_| "[]".to_string())
}

fn build_meta(item: &ZoteroItem) -> String {
    json!({
        "literature": item.to_lit_record(),
        "zotero": {
            "item_type": item.item_type,
            "tags": item.tags,
        },
    })
    .to_string()
}

/// Imports every key in `keys` into `project_id`, one item at a time. A
/// failing item is recorded in its own `ImportOutcome` and does not stop
/// the rest from being imported.
pub async fn import_items(
    state: &AppState,
    client: &dyn ZoteroClient,
    project_id: &str,
    keys: &[String],
    with_pdf: bool,
) -> Vec<ImportOutcome> {
    let mut outcomes = Vec::with_capacity(keys.len());
    for key in keys {
        let outcome = match import_one(state, client, project_id, key, with_pdf).await {
            Ok(source) => ImportOutcome {
                key: key.clone(),
                source: Some(source),
                error: None,
            },
            Err(err) => ImportOutcome {
                key: key.clone(),
                source: None,
                error: Some(err),
            },
        };
        outcomes.push(outcome);
    }
    outcomes
}

async fn import_one(
    state: &AppState,
    client: &dyn ZoteroClient,
    project_id: &str,
    key: &str,
    with_pdf: bool,
) -> Result<SourceRecord, String> {
    if let Some(existing) = sources::find_source_by_zotero_key(&state.pool, project_id, key)
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(existing);
    }

    let item = client.get_item(key).await.map_err(|e| e.to_string())?;

    let doi_norm = item
        .doi
        .as_deref()
        .map(normalize_doi)
        .filter(|d| !d.is_empty());
    if let Some(doi) = &doi_norm {
        if let Some(existing) = sources::find_source_by_doi(&state.pool, project_id, doi)
            .await
            .map_err(|e| e.to_string())?
        {
            sources::set_zotero_key(&state.pool, &existing.id, key, item.citekey.as_deref())
                .await
                .map_err(|e| e.to_string())?;
            return sources::get(&state.pool, &existing.id)
                .await
                .map_err(|e| e.to_string());
        }
    }

    if with_pdf {
        if let Some(attachment_key) = &item.pdf_attachment_key {
            return import_with_pdf(state, client, project_id, &item, attachment_key).await;
        }
    }

    import_reference_only(state, project_id, &item).await
}

async fn import_with_pdf(
    state: &AppState,
    client: &dyn ZoteroClient,
    project_id: &str,
    item: &ZoteroItem,
    attachment_key: &str,
) -> Result<SourceRecord, String> {
    let bytes = client
        .get_pdf(attachment_key)
        .await
        .map_err(|e| e.to_string())?;
    if !bytes.starts_with(b"%PDF-") {
        return Err("die heruntergeladene Datei war kein gültiges PDF".to_string());
    }

    let record = item.to_lit_record();
    let authors_json = authors_to_json(item);
    let doi_norm = item
        .doi
        .as_deref()
        .map(normalize_doi)
        .filter(|d| !d.is_empty());

    let source = sources::create_bibliographic(
        &state.pool,
        project_id,
        "pdf",
        &record.title,
        Some(&authors_json),
        record.year.map(|y| y as i64),
        doi_norm.as_deref(),
        item.url.as_deref(),
    )
    .await
    .map_err(|e| e.to_string())?;
    sources::set_zotero_key(&state.pool, &source.id, &item.key, item.citekey.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    sources::set_meta(&state.pool, &source.id, &build_meta(item))
        .await
        .map_err(|e| e.to_string())?;

    let rel_path = format!("{project_id}/sources/{}.pdf", source.id);
    let abs_path = state.files_dir.join(&rel_path);
    if let Some(parent) = abs_path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
    }
    tokio::fs::write(&abs_path, &bytes)
        .await
        .map_err(|e| e.to_string())?;
    sources::set_file_path(&state.pool, &source.id, &rel_path)
        .await
        .map_err(|e| e.to_string())?;

    crate::sources::service::spawn_ingest(state.clone(), source.id.clone());

    sources::get(&state.pool, &source.id)
        .await
        .map_err(|e| e.to_string())
}

async fn import_reference_only(
    state: &AppState,
    project_id: &str,
    item: &ZoteroItem,
) -> Result<SourceRecord, String> {
    let record = item.to_lit_record();
    let authors_json = authors_to_json(item);
    let doi_norm = item
        .doi
        .as_deref()
        .map(normalize_doi)
        .filter(|d| !d.is_empty());
    let url = item
        .url
        .clone()
        .or_else(|| doi_norm.as_deref().map(|d| format!("https://doi.org/{d}")));

    let source = sources::create_bibliographic(
        &state.pool,
        project_id,
        "zotero",
        &record.title,
        Some(&authors_json),
        record.year.map(|y| y as i64),
        doi_norm.as_deref(),
        url.as_deref(),
    )
    .await
    .map_err(|e| e.to_string())?;
    sources::set_zotero_key(&state.pool, &source.id, &item.key, item.citekey.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    sources::set_meta(&state.pool, &source.id, &build_meta(item))
        .await
        .map_err(|e| e.to_string())?;

    let text = item
        .abstract_note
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
    sources::replace_chunks(&state.pool, &source.id, std::slice::from_ref(&draft))
        .await
        .map_err(|e| e.to_string())?;

    if let Err(err) = state.indexer.index_source(&state.pool, &source.id).await {
        tracing::warn!(error = %err, source_id = %source.id, "chunk indexer failed for zotero import");
    }
    sources::set_status(&state.pool, &source.id, "ready", None)
        .await
        .map_err(|e| e.to_string())?;

    sources::get(&state.pool, &source.id)
        .await
        .map_err(|e| e.to_string())
}
