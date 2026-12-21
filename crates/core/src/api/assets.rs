//! Documents as project assets: Typst sources, rendered to PDF and SVG
//! previews. Other kinds (`latex`, `pptx`, `docx`) are recognised by the
//! schema already but not implemented yet.

use axum::extract::{Path, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::db::assets::{self, AssetRecord, AssetVersionRecord};
use crate::db::projects;
use crate::docs::service::{self, ServiceError};
use crate::docs::store;
use crate::docs::typst::MAX_SOURCE_BYTES;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

const UNSUPPORTED_KIND_MESSAGE: &str = "Dieses Format wird noch nicht unterstützt.";

fn map_service_error(err: ServiceError) -> ApiError {
    match err {
        ServiceError::Db(e) => ApiError::from(e),
        ServiceError::Io(e) => ApiError::Internal(anyhow::anyhow!(e)),
    }
}

fn check_source_size(source: &str) -> ApiResult<()> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(ApiError::BadRequest(
            "Quelltext ist zu groß (maximal 1 MiB).".into(),
        ));
    }
    Ok(())
}

/// Lower-case ASCII slug for a downloaded file's name: non-alphanumerics
/// collapse to `-`, an empty result falls back to "dokument".
fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_was_dash = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_was_dash = false;
        } else if !last_was_dash && !out.is_empty() {
            out.push('-');
            last_was_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "dokument".to_string()
    } else {
        out
    }
}

#[derive(Debug, Serialize)]
pub struct AssetResponse {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub title: String,
    pub current_version: i64,
    /// Status of the current version (`rendering`/`ready`/`failed`), or
    /// `None` for an asset that somehow has no version yet.
    pub status: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
pub struct AssetVersionResponse {
    pub id: String,
    pub asset_id: String,
    pub version: i64,
    pub status: String,
    pub error: Option<String>,
    pub note: Option<String>,
    pub created_by_message_id: Option<String>,
    pub has_output: bool,
    pub preview_count: i64,
    pub created_at: String,
}

impl From<AssetVersionRecord> for AssetVersionResponse {
    fn from(r: AssetVersionRecord) -> Self {
        Self {
            id: r.id,
            asset_id: r.asset_id,
            version: r.version,
            status: r.status,
            error: r.error,
            note: r.note,
            created_by_message_id: r.created_by_message_id,
            has_output: r.output_path.is_some(),
            preview_count: r.preview_count,
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AssetDetailResponse {
    pub asset: AssetResponse,
    pub versions: Vec<AssetVersionResponse>,
}

async fn to_response(pool: &SqlitePool, record: AssetRecord) -> ApiResult<AssetResponse> {
    let status = if record.current_version > 0 {
        Some(
            assets::get_version(pool, &record.id, record.current_version)
                .await?
                .status,
        )
    } else {
        None
    };
    Ok(AssetResponse {
        id: record.id,
        project_id: record.project_id,
        kind: record.kind,
        title: record.title,
        current_version: record.current_version,
        status,
        created_at: record.created_at,
        updated_at: record.updated_at,
    })
}

async fn to_detail_response(
    pool: &SqlitePool,
    record: AssetRecord,
) -> ApiResult<AssetDetailResponse> {
    let versions = assets::list_versions(pool, &record.id).await?;
    let asset = to_response(pool, record).await?;
    Ok(AssetDetailResponse {
        asset,
        versions: versions.into_iter().map(Into::into).collect(),
    })
}

// --- assets ---------------------------------------------------------------

pub async fn list_for_project(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> ApiResult<Json<Vec<AssetResponse>>> {
    projects::get(&state.pool, &project_id).await?;
    let records = assets::list_for_project(&state.pool, &project_id).await?;
    let mut out = Vec::with_capacity(records.len());
    for record in records {
        out.push(to_response(&state.pool, record).await?);
    }
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
pub struct CreateAssetRequest {
    pub kind: String,
    pub title: String,
    pub source: String,
}

pub async fn create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<CreateAssetRequest>,
) -> ApiResult<(StatusCode, Json<AssetDetailResponse>)> {
    projects::get(&state.pool, &project_id).await?;
    check_source_size(&body.source)?;

    let result = match body.kind.as_str() {
        "typst" => {
            service::create_typst_asset(&state, &project_id, &body.title, &body.source, None)
                .await
                .map_err(map_service_error)?
        }
        "latex" => {
            service::create_latex_asset(&state, &project_id, &body.title, &body.source, None)
                .await
                .map_err(map_service_error)?
        }
        _ => return Err(ApiError::BadRequest(UNSUPPORTED_KIND_MESSAGE.into())),
    };
    let versions = vec![result.version.into()];
    let asset = to_response(&state.pool, result.asset).await?;
    Ok((
        StatusCode::CREATED,
        Json(AssetDetailResponse { asset, versions }),
    ))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<AssetDetailResponse>> {
    let record = assets::get(&state.pool, &id).await?;
    Ok(Json(to_detail_response(&state.pool, record).await?))
}

#[derive(Debug, Deserialize, Default)]
pub struct UpdateAssetRequest {
    pub title: Option<String>,
}

pub async fn patch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateAssetRequest>,
) -> ApiResult<Json<AssetResponse>> {
    let record = match body.title {
        Some(title) => assets::rename(&state.pool, &id, &title).await?,
        None => assets::get(&state.pool, &id).await?,
    };
    Ok(Json(to_response(&state.pool, record).await?))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let record = assets::get(&state.pool, &id).await?;
    service::delete_asset(&state, &record)
        .await
        .map_err(map_service_error)?;
    Ok(StatusCode::NO_CONTENT)
}

// --- versions ---------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct AddVersionRequest {
    pub source: String,
    #[serde(default)]
    pub note: Option<String>,
}

pub async fn add_version(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<AddVersionRequest>,
) -> ApiResult<(StatusCode, Json<AssetVersionResponse>)> {
    let asset = assets::get(&state.pool, &id).await?;
    check_source_size(&body.source)?;

    let version = match asset.kind.as_str() {
        "typst" => {
            service::add_typst_version(&state, &id, &body.source, body.note.as_deref(), None)
                .await
                .map_err(map_service_error)?
        }
        "latex" => {
            service::add_latex_version(&state, &id, &body.source, body.note.as_deref(), None)
                .await
                .map_err(map_service_error)?
        }
        _ => return Err(ApiError::BadRequest(UNSUPPORTED_KIND_MESSAGE.into())),
    };
    Ok((StatusCode::CREATED, Json(version.into())))
}

/// Reads a version's file at `rel_path` (relative to `files_dir`),
/// turning a missing file into a 404 instead of a 500 - the DB row can
/// outlive the file in ordinary failure modes (e.g. a render that failed
/// before writing an output), so this is an expected case, not a bug.
async fn read_version_file(
    state: &AppState,
    rel_path: &std::path::Path,
    missing_message: &str,
) -> ApiResult<Vec<u8>> {
    let abs_path = state.files_dir.join(rel_path);
    tokio::fs::read(&abs_path).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ApiError::NotFound(missing_message.to_string())
        } else {
            ApiError::Internal(anyhow::anyhow!(err))
        }
    })
}

pub async fn get_source(
    State(state): State<AppState>,
    Path((id, version)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let record = assets::get_version(&state.pool, &id, version).await?;
    let rel_path = record.source_path.ok_or_else(|| {
        ApiError::NotFound("Quelltext ist für diese Version nicht vorhanden".into())
    })?;
    let bytes = read_version_file(
        &state,
        std::path::Path::new(&rel_path),
        "Quelltext fehlt auf der Festplatte",
    )
    .await?;
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], bytes).into_response())
}

pub async fn get_output(
    State(state): State<AppState>,
    Path((id, version)): Path<(String, i64)>,
) -> ApiResult<Response> {
    let record = assets::get_version(&state.pool, &id, version).await?;
    let asset = assets::get(&state.pool, &id).await?;
    let rel_path = record
        .output_path
        .ok_or_else(|| ApiError::NotFound("Für diese Version gibt es kein PDF".into()))?;
    let bytes = read_version_file(
        &state,
        std::path::Path::new(&rel_path),
        "PDF fehlt auf der Festplatte",
    )
    .await?;
    let filename = slugify(&asset.title);
    Ok((
        [
            (header::CONTENT_TYPE, "application/pdf".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("inline; filename=\"{filename}.pdf\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

pub async fn get_preview(
    State(state): State<AppState>,
    Path((id, version, page)): Path<(String, i64, i64)>,
) -> ApiResult<Response> {
    let record = assets::get_version(&state.pool, &id, version).await?;
    let asset = assets::get(&state.pool, &id).await?;
    let rel_path = store::preview_path(&asset.project_id, &id, record.version, page);
    let bytes = read_version_file(&state, &rel_path, "Vorschauseite wurde nicht gefunden").await?;

    // The SVG comes from a rendered Typst source, which may ultimately
    // come from model/user content: these headers keep a browser from
    // executing anything embedded in it or guessing a different
    // content type for it.
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("image/svg+xml"),
            ),
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(
                    "default-src 'none'; style-src 'unsafe-inline'; img-src data:",
                ),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        bytes,
    )
        .into_response())
}
