//! Creates document assets and versions.
//!
//! Typst sources render inline (Typst is fast enough that a background
//! job isn't worth the complexity) and the result - `ready` with its
//! outputs, or `failed` with the error - is recorded before the call
//! returns. LaTeX sources compile via the external `tectonic`, which can
//! take a while (minutes, on a first run that downloads TeX files): the
//! version is created as `rendering` and the HTTP call returns
//! immediately with that status, while a spawned background task moves it
//! on to `ready`/`failed` once the compile finishes, errors, or panics.
//!
//! Either way the source itself is always kept on disk, even on failure,
//! so a broken render can be inspected and retried as a new version.

use std::panic::AssertUnwindSafe;

use futures::FutureExt;

use crate::bibliography::{build_bib_sources, to_bibtex};
use crate::db::assets::{self, AssetRecord, AssetVersionRecord};
use crate::db::sources as db_sources;
use crate::db::DbError;
use crate::docs::latex::RenderError as LatexRenderError;
use crate::docs::outline::SlideOutline;
use crate::docs::store;
use crate::docs::typst::RenderError as TypstRenderError;
use crate::state::AppState;

/// File name a Typst source can reference via `#bibliography("refs.bib")`.
const BIBLIOGRAPHY_FILE_NAME: &str = "refs.bib";

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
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

    let source_rel = store::source_path(&asset.project_id, &asset.id, version.version, "typ");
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
            let output_rel =
                store::output_path(&asset.project_id, &asset.id, version.version, "pdf");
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

fn render_error_message(err: &TypstRenderError) -> String {
    err.to_string()
}

/// Adds and renders (in the background) a new LaTeX asset's first
/// version.
pub async fn create_latex_asset(
    state: &AppState,
    project_id: &str,
    title: &str,
    source: &str,
    message_id: Option<&str>,
) -> Result<AssetWithVersion, ServiceError> {
    let asset = assets::create(&state.pool, project_id, "latex", title).await?;
    let version = start_latex_version(state, &asset, source, None, message_id).await?;
    let asset = assets::get(&state.pool, &asset.id).await?;
    Ok(AssetWithVersion { asset, version })
}

/// Adds and renders (in the background) a new version of an existing
/// LaTeX asset.
pub async fn add_latex_version(
    state: &AppState,
    asset_id: &str,
    source: &str,
    note: Option<&str>,
    message_id: Option<&str>,
) -> Result<AssetVersionRecord, ServiceError> {
    let asset = assets::get(&state.pool, asset_id).await?;
    start_latex_version(state, &asset, source, note, message_id).await
}

/// Allocates the next version and writes `source` to disk (so it is kept
/// even if the compile that follows never finishes), then spawns the
/// actual compile in the background and returns the version immediately
/// with status `rendering`.
async fn start_latex_version(
    state: &AppState,
    asset: &AssetRecord,
    source: &str,
    note: Option<&str>,
    message_id: Option<&str>,
) -> Result<AssetVersionRecord, ServiceError> {
    let version = assets::add_version(&state.pool, &asset.id, None, note, message_id).await?;

    let source_rel = store::source_path(&asset.project_id, &asset.id, version.version, "tex");
    let source_abs = state.files_dir.join(&source_rel);
    if let Some(parent) = source_abs.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&source_abs, source).await?;
    let version = assets::set_version_source_path(
        &state.pool,
        &asset.id,
        version.version,
        &source_rel.to_string_lossy(),
    )
    .await?;

    spawn_latex_render(
        state.clone(),
        asset.clone(),
        version.version,
        source.to_string(),
    );

    Ok(version)
}

/// Runs the actual LaTeX compile on the background runtime. Whatever
/// happens - the compile fails, writing the output fails, or the task
/// panics outright - the version is guaranteed to leave `rendering`
/// behind: [`render_latex_version`] itself records `ready` on success, and
/// here any `Err` or caught panic is recorded as `failed`.
fn spawn_latex_render(state: AppState, asset: AssetRecord, version: i64, source: String) {
    tokio::spawn(async move {
        let result = AssertUnwindSafe(render_latex_version(&state, &asset, version, &source))
            .catch_unwind()
            .await;

        let message = match result {
            Ok(Ok(())) => None,
            Ok(Err(message)) => Some(message),
            Err(_panic) => {
                tracing::error!(asset_id = %asset.id, version, "LaTeX render panicked");
                Some("interner Fehler beim Rendern".to_string())
            }
        };

        if let Some(message) = message {
            tracing::error!(error = %message, asset_id = %asset.id, version, "LaTeX render failed");
            if let Err(err) = assets::set_version_result(
                &state.pool,
                &asset.id,
                version,
                "failed",
                None,
                0,
                Some(&message),
            )
            .await
            {
                tracing::error!(error = %err, asset_id = %asset.id, version, "failed to record LaTeX render failure");
            }
        }
    });
}

/// Compiles `source` and, on success, writes the PDF and records the
/// version as `ready` itself (so the caller only has anything left to do
/// on failure). `Err` carries the human-readable message to record.
async fn render_latex_version(
    state: &AppState,
    asset: &AssetRecord,
    version: i64,
    source: &str,
) -> Result<(), String> {
    let bib_sources = db_sources::list_for_project(&state.pool, &asset.project_id)
        .await
        .map_err(|e| e.to_string())?;
    let bib = to_bibtex(&build_bib_sources(&bib_sources));
    let files = vec![(BIBLIOGRAPHY_FILE_NAME.to_string(), bib.into_bytes())];

    let output = state
        .latex
        .compile(source, &files)
        .await
        .map_err(|err: LatexRenderError| err.to_string())?;

    let output_rel = store::output_path(&asset.project_id, &asset.id, version, "pdf");
    let output_abs = state.files_dir.join(&output_rel);
    if let Some(parent) = output_abs.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
    }
    tokio::fs::write(&output_abs, &output.pdf)
        .await
        .map_err(|e| e.to_string())?;

    assets::set_version_result(
        &state.pool,
        &asset.id,
        version,
        "ready",
        Some(&output_rel.to_string_lossy()),
        0,
        None,
    )
    .await
    .map_err(|e| e.to_string())?;

    Ok(())
}

/// Adds and renders (in the background) a new `.pptx` asset's first
/// version, via the external `officecli` (see `docs::office`). Same
/// shape as the LaTeX path: the version is created as `rendering` and
/// the call returns immediately.
pub async fn create_pptx_asset(
    state: &AppState,
    project_id: &str,
    title: &str,
    outline: &SlideOutline,
    message_id: Option<&str>,
) -> Result<AssetWithVersion, ServiceError> {
    let asset = assets::create(&state.pool, project_id, "pptx", title).await?;
    let version = start_pptx_version(state, &asset, outline, None, message_id).await?;
    let asset = assets::get(&state.pool, &asset.id).await?;
    Ok(AssetWithVersion { asset, version })
}

/// Adds and renders (in the background) a new version of an existing
/// `.pptx` asset.
pub async fn add_pptx_version(
    state: &AppState,
    asset_id: &str,
    outline: &SlideOutline,
    note: Option<&str>,
    message_id: Option<&str>,
) -> Result<AssetVersionRecord, ServiceError> {
    let asset = assets::get(&state.pool, asset_id).await?;
    start_pptx_version(state, &asset, outline, note, message_id).await
}

/// Allocates the next version and writes the outline (pretty-printed) to
/// disk as its source, then spawns the actual `officecli` run in the
/// background and returns the version immediately with status
/// `rendering`.
async fn start_pptx_version(
    state: &AppState,
    asset: &AssetRecord,
    outline: &SlideOutline,
    note: Option<&str>,
    message_id: Option<&str>,
) -> Result<AssetVersionRecord, ServiceError> {
    let version = assets::add_version(&state.pool, &asset.id, None, note, message_id).await?;

    let source_rel = store::source_path(&asset.project_id, &asset.id, version.version, "json");
    let source_abs = state.files_dir.join(&source_rel);
    if let Some(parent) = source_abs.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let pretty = serde_json::to_string_pretty(outline)?;
    tokio::fs::write(&source_abs, pretty).await?;
    let version = assets::set_version_source_path(
        &state.pool,
        &asset.id,
        version.version,
        &source_rel.to_string_lossy(),
    )
    .await?;

    spawn_office_render(
        state.clone(),
        asset.clone(),
        version.version,
        outline.clone(),
    );

    Ok(version)
}

/// Runs the actual `officecli` build on the background runtime, exactly
/// like [`spawn_latex_render`]: whatever happens, the version is
/// guaranteed to leave `rendering` behind.
fn spawn_office_render(state: AppState, asset: AssetRecord, version: i64, outline: SlideOutline) {
    tokio::spawn(async move {
        let result = AssertUnwindSafe(render_pptx_version(&state, &asset, version, &outline))
            .catch_unwind()
            .await;

        let message = match result {
            Ok(Ok(())) => None,
            Ok(Err(message)) => Some(message),
            Err(_panic) => {
                tracing::error!(asset_id = %asset.id, version, "Office render panicked");
                Some("interner Fehler beim Rendern".to_string())
            }
        };

        if let Some(message) = message {
            tracing::error!(error = %message, asset_id = %asset.id, version, "Office render failed");
            if let Err(err) = assets::set_version_result(
                &state.pool,
                &asset.id,
                version,
                "failed",
                None,
                0,
                Some(&message),
            )
            .await
            {
                tracing::error!(error = %err, asset_id = %asset.id, version, "failed to record Office render failure");
            }
        }
    });
}

/// Builds `outline` into a `.pptx` and, on success, writes the file and
/// its SVG previews and records the version as `ready` itself.
async fn render_pptx_version(
    state: &AppState,
    asset: &AssetRecord,
    version: i64,
    outline: &SlideOutline,
) -> Result<(), String> {
    let output = state
        .office
        .build_pptx(outline)
        .await
        .map_err(|err| err.to_string())?;

    let output_rel = store::output_path(&asset.project_id, &asset.id, version, "pptx");
    let output_abs = state.files_dir.join(&output_rel);
    if let Some(parent) = output_abs.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
    }
    tokio::fs::write(&output_abs, &output.file)
        .await
        .map_err(|e| e.to_string())?;

    for (index, svg) in output.svg_pages.iter().enumerate() {
        let page = (index + 1) as i64;
        let preview_rel = store::preview_path(&asset.project_id, &asset.id, version, page);
        let preview_abs = state.files_dir.join(&preview_rel);
        tokio::fs::write(&preview_abs, svg)
            .await
            .map_err(|e| e.to_string())?;
    }

    assets::set_version_result(
        &state.pool,
        &asset.id,
        version,
        "ready",
        Some(&output_rel.to_string_lossy()),
        output.svg_pages.len() as i64,
        None,
    )
    .await
    .map_err(|e| e.to_string())?;

    Ok(())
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
