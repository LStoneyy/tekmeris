use crate::db::sources::{self, SourcePatch, SourceRecord};
use crate::sources::chunking::{chunk_document, ChunkOptions};
use crate::state::AppState;
use crate::web::fetch::{download_pdf, fetch_page, FetchError, FetchOptions};
use crate::web::search::normalize_url;

#[derive(Debug, thiserror::Error)]
pub enum SaveWebSourceError {
    #[error(transparent)]
    Fetch(#[from] FetchError),
    #[error("Datenbankfehler: {0}")]
    Db(#[from] crate::db::DbError),
    #[error("Dateisystemfehler: {0}")]
    Io(#[from] std::io::Error),
}

/// Fetches `url`, stores it as a `web` source (creating it, or updating
/// the existing one if the project already has a source for this exact
/// URL), chunks it and hands it to the indexer. A PDF response is routed
/// to the normal PDF ingest path instead of the markdown one.
pub async fn save_web_source(
    state: &AppState,
    project_id: &str,
    url: &str,
) -> Result<SourceRecord, SaveWebSourceError> {
    let opts = FetchOptions::default();
    match fetch_page(url, &opts).await {
        Ok(page) => save_fetched_page(state, project_id, page).await,
        Err(FetchError::IsPdf { url: pdf_url }) => {
            save_pdf_page(state, project_id, &pdf_url, &opts).await
        }
        Err(err) => Err(err.into()),
    }
}

/// Stores an already-fetched page as a `web` source: creates it (or
/// updates the existing one for the same normalised URL), chunks it and
/// hands it to the indexer. Split out from `save_web_source` so tests
/// can fetch with `FetchOptions { allow_private: true, .. }` against a
/// local mock server and still exercise the real storage/chunk/index
/// path afterwards.
pub async fn save_fetched_page(
    state: &AppState,
    project_id: &str,
    page: crate::web::fetch::FetchedPage,
) -> Result<SourceRecord, SaveWebSourceError> {
    let normalized = normalize_url(&page.final_url);
    let title = page
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| normalized.clone());

    let existing = sources::find_web_source_by_url(&state.pool, project_id, &normalized).await?;
    let record = match existing {
        Some(record) => {
            sources::update(
                &state.pool,
                &record.id,
                SourcePatch {
                    title: Some(title),
                    url: Some(Some(normalized.clone())),
                    ..Default::default()
                },
            )
            .await?
        }
        None => {
            let record = sources::create(&state.pool, project_id, "web", &title, None).await?;
            sources::update(
                &state.pool,
                &record.id,
                SourcePatch {
                    url: Some(Some(normalized.clone())),
                    ..Default::default()
                },
            )
            .await?
        }
    };

    sources::set_status(&state.pool, &record.id, "processing", None).await?;

    let rel_path = format!("{project_id}/sources/{}.md", record.id);
    let abs_path = state.files_dir.join(&rel_path);
    if let Some(parent) = abs_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&abs_path, page.markdown.as_bytes()).await?;
    sources::set_file_path(&state.pool, &record.id, &rel_path).await?;
    sources::set_fetched_at(&state.pool, &record.id, &page.fetched_at).await?;

    let drafts = chunk_document(&page.text_blocks, ChunkOptions::default());
    sources::replace_chunks(&state.pool, &record.id, &drafts).await?;

    if let Err(err) = state.indexer.index_source(&state.pool, &record.id).await {
        tracing::warn!(error = %err, source_id = %record.id, "chunk indexer failed for web source");
    }

    sources::set_status(&state.pool, &record.id, "ready", None).await?;
    Ok(sources::get(&state.pool, &record.id).await?)
}

async fn save_pdf_page(
    state: &AppState,
    project_id: &str,
    pdf_url: &str,
    opts: &FetchOptions,
) -> Result<SourceRecord, SaveWebSourceError> {
    let normalized = normalize_url(pdf_url);
    let (bytes, final_url) = download_pdf(pdf_url, opts).await?;
    let normalized = normalize_url(&final_url).max(normalized);

    let existing = sources::find_web_source_by_url(&state.pool, project_id, &normalized).await?;
    let title = normalized.clone();
    let record = match existing {
        Some(record) => record,
        None => sources::create(&state.pool, project_id, "pdf", &title, None).await?,
    };
    sources::update(
        &state.pool,
        &record.id,
        SourcePatch {
            url: Some(Some(normalized)),
            ..Default::default()
        },
    )
    .await?;

    let rel_path = format!("{project_id}/sources/{}.pdf", record.id);
    let abs_path = state.files_dir.join(&rel_path);
    if let Some(parent) = abs_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&abs_path, &bytes).await?;
    sources::set_file_path(&state.pool, &record.id, &rel_path).await?;

    crate::sources::service::ingest_source(state, &record.id)
        .await
        .map_err(|e| SaveWebSourceError::Io(std::io::Error::other(e.to_string())))?;

    Ok(sources::get(&state.pool, &record.id).await?)
}
