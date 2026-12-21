//! Creates Typst assets and versions: writes the source to disk, renders
//! it inline (Typst is fast enough that a background job isn't worth the
//! complexity yet), and records the result - `ready` with its outputs, or
//! `failed` with the error, the source itself always kept either way so
//! a broken render can be fixed and retried as a new version.

use crate::bibliography::{build_bib_sources, to_bibtex};
use crate::db::assets::{self, AssetRecord, AssetVersionRecord};
use crate::db::sources as db_sources;
use crate::db::DbError;
use crate::docs::store;
use crate::docs::typst::RenderError;
use crate::state::AppState;

/// File name a Typst source can reference via `#bibliography("refs.bib")`.
const BIBLIOGRAPHY_FILE_NAME: &str = "refs.bib";

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
}

/// An asset together with the version just created for it.
#[derive(Debug, Clone)]
pub struct AssetWithVersion {
    pub asset: AssetRecord,
    pub version: AssetVersionRecord,
}

/// Creates a new Typst asset and renders its first version.
pub async fn create_typst_asset(
    state: &AppState,
    project_id: &str,
    title: &str,
    source: &str,
    message_id: Option<&str>,
) -> Result<AssetWithVersion, ServiceError> {
    let asset = assets::create(&state.pool, project_id, "typst", title).await?;
    let version = render_typst_version(state, &asset, source, None, message_id).await?;
    let asset = assets::get(&state.pool, &asset.id).await?;
    Ok(AssetWithVersion { asset, version })
}

/// Adds and renders a new version of an existing Typst asset.
pub async fn add_typst_version(
    state: &AppState,
    asset_id: &str,
    source: &str,
    note: Option<&str>,
    message_id: Option<&str>,
) -> Result<AssetVersionRecord, ServiceError> {
    let asset = assets::get(&state.pool, asset_id).await?;
    render_typst_version(state, &asset, source, note, message_id).await
}

/// Allocates the next version, writes `source` to disk, renders it, and
/// records whichever outcome results. Shared by [`create_typst_asset`]
/// and [`add_typst_version`].
async fn render_typst_version(
    state: &AppState,
    asset: &AssetRecord,
    source: &str,
    note: Option<&str>,
    message_id: Option<&str>,
) -> Result<AssetVersionRecord, ServiceError> {
    let version = assets::add_version(&state.pool, &asset.id, None, note, message_id).await?;

    let source_rel = store::source_path(&asset.project_id, &asset.id, version.version);
    let source_abs = state.files_dir.join(&source_rel);
    if let Some(parent) = source_abs.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&source_abs, source).await?;
    assets::set_version_source_path(
        &state.pool,
        &asset.id,
        version.version,
        &source_rel.to_string_lossy(),
    )
    .await?;

    let bib_sources = db_sources::list_for_project(&state.pool, &asset.project_id).await?;
    let bib = to_bibtex(&build_bib_sources(&bib_sources));
    let files = vec![(BIBLIOGRAPHY_FILE_NAME.to_string(), bib.into_bytes())];

    match state.renderer.render(source, &files).await {
        Ok(output) => {
            let output_rel = store::output_path(&asset.project_id, &asset.id, version.version);
            let output_abs = state.files_dir.join(&output_rel);
            tokio::fs::write(&output_abs, &output.pdf).await?;

            for (index, svg) in output.svg_pages.iter().enumerate() {
                let page = (index + 1) as i64;
                let preview_rel =
                    store::preview_path(&asset.project_id, &asset.id, version.version, page);
                let preview_abs = state.files_dir.join(&preview_rel);
                tokio::fs::write(&preview_abs, svg).await?;
            }

            let updated = assets::set_version_result(
                &state.pool,
                &asset.id,
                version.version,
                "ready",
                Some(&output_rel.to_string_lossy()),
                output.svg_pages.len() as i64,
                None,
            )
            .await?;
            Ok(updated)
        }
        Err(err) => {
            let message = render_error_message(&err);
            let updated = assets::set_version_result(
                &state.pool,
                &asset.id,
                version.version,
                "failed",
                None,
                0,
                Some(&message),
            )
            .await?;
            Ok(updated)
        }
    }
}

fn render_error_message(err: &RenderError) -> String {
    err.to_string()
}

/// Removes an asset's directory (every version's files) from disk, then
/// deletes it from the database (cascading to its versions). Best-effort
/// on the file removal: a missing directory (e.g. an asset that never
/// got a version rendered) is not an error.
pub async fn delete_asset(state: &AppState, asset: &AssetRecord) -> Result<(), ServiceError> {
    let dir = state
        .files_dir
        .join(store::asset_dir(&asset.project_id, &asset.id));
    match tokio::fs::remove_dir_all(&dir).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    assets::delete(&state.pool, &asset.id).await?;
    Ok(())
}
