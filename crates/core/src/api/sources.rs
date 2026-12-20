use axum::extract::{Multipart, Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;

use super::util::deserialize_some;
use crate::db::projects;
use crate::db::sources::{self, ChunkRecord, SourcePatch, SourceRecord};
use crate::error::{ApiError, ApiResult};
use crate::sources::service::{self, UploadError};
use crate::state::AppState;

fn map_upload_error(err: UploadError) -> ApiError {
    match err {
        UploadError::UnsupportedKind => {
            ApiError::UnprocessableEntity("unsupported file type".into())
        }
        UploadError::TooLarge => ApiError::UnprocessableEntity("file too large".into()),
        UploadError::Db(e) => ApiError::from(e),
        UploadError::Io(e) => ApiError::Internal(anyhow::anyhow!(e)),
    }
}

#[derive(Debug, Serialize)]
pub struct SourceResponse {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub title: String,
    pub authors: Option<Value>,
    pub year: Option<i64>,
    pub doi: Option<String>,
    pub url: Option<String>,
    pub zotero_key: Option<String>,
    pub citekey: Option<String>,
    pub file_path: Option<String>,
    pub fetched_at: Option<String>,
    pub meta: Option<Value>,
    pub status: String,
    pub error: Option<String>,
    pub created_at: String,
    pub chunk_count: i64,
}

pub(crate) async fn to_response(
    pool: &SqlitePool,
    record: SourceRecord,
) -> ApiResult<SourceResponse> {
    let chunk_count = sources::chunk_count(pool, &record.id).await?;
    Ok(SourceResponse {
        authors: record.authors.and_then(|a| serde_json::from_str(&a).ok()),
        meta: record.meta.and_then(|m| serde_json::from_str(&m).ok()),
        id: record.id,
        project_id: record.project_id,
        kind: record.kind,
        title: record.title,
        year: record.year,
        doi: record.doi,
        url: record.url,
        zotero_key: record.zotero_key,
        citekey: record.citekey,
        file_path: record.file_path,
        fetched_at: record.fetched_at,
        status: record.status,
        error: record.error,
        created_at: record.created_at,
        chunk_count,
    })
}

#[derive(Debug, Serialize)]
pub struct ChunkResponse {
    pub id: String,
    pub source_id: String,
    pub ordinal: i64,
    pub text: String,
    pub page_from: Option<i64>,
    pub page_to: Option<i64>,
    pub section: Option<String>,
    pub token_count: i64,
}

impl From<ChunkRecord> for ChunkResponse {
    fn from(r: ChunkRecord) -> Self {
        Self {
            id: r.id,
            source_id: r.source_id,
            ordinal: r.ordinal,
            text: r.text,
            page_from: r.page_from,
            page_to: r.page_to,
            section: r.section,
            token_count: r.token_count,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ChunkSourceInfo {
    pub id: String,
    pub title: String,
    pub kind: String,
}

#[derive(Debug, Serialize)]
pub struct ChunkWithContextResponse {
    #[serde(flatten)]
    pub chunk: ChunkResponse,
    pub source: ChunkSourceInfo,
    pub prev_chunk_id: Option<String>,
    pub next_chunk_id: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct UpdateSourceRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub authors: Option<Option<Vec<String>>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub year: Option<Option<i64>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub doi: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub url: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub citekey: Option<Option<String>>,
}

#[derive(Debug, Deserialize, Default)]
pub struct ChunkListQuery {
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

/// `POST /projects/{id}/sources`: accepts a multipart body with a `file`
/// field, stores it, and creates the (still `pending`) source row.
/// Ingestion happens in the background; poll the source to see it
/// progress to `processing`/`ready`/`failed`.
pub async fn create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    mut multipart: Multipart,
) -> ApiResult<(StatusCode, Json<SourceResponse>)> {
    projects::get(&state.pool, &project_id).await?;

    let mut filename: Option<String> = None;
    let mut bytes: Option<bytes::Bytes> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::BadRequest(format!("invalid multipart body: {e}")))?
    {
        if field.name() == Some("file") {
            filename = field.file_name().map(|s| s.to_string());
            bytes = Some(
                field
                    .bytes()
                    .await
                    .map_err(|e| ApiError::BadRequest(format!("reading upload: {e}")))?,
            );
        }
    }

    let filename =
        filename.ok_or_else(|| ApiError::BadRequest("missing 'file' field".to_string()))?;
    let bytes = bytes.ok_or_else(|| ApiError::BadRequest("missing 'file' field".to_string()))?;

    let record = service::create_upload_source(&state, &project_id, &filename, &bytes)
        .await
        .map_err(map_upload_error)?;
    let response = to_response(&state.pool, record).await?;
    Ok((StatusCode::CREATED, Json(response)))
}

pub async fn list_for_project(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> ApiResult<Json<Vec<SourceResponse>>> {
    projects::get(&state.pool, &project_id).await?;
    let records = sources::list_for_project(&state.pool, &project_id).await?;
    let mut out = Vec::with_capacity(records.len());
    for record in records {
        out.push(to_response(&state.pool, record).await?);
    }
    Ok(Json(out))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<SourceResponse>> {
    let record = sources::get(&state.pool, &id).await?;
    Ok(Json(to_response(&state.pool, record).await?))
}

pub async fn patch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateSourceRequest>,
) -> ApiResult<Json<SourceResponse>> {
    let record = sources::update(
        &state.pool,
        &id,
        SourcePatch {
            title: body.title,
            authors: body
                .authors
                .map(|opt| opt.map(|v| serde_json::to_string(&v).unwrap())),
            year: body.year,
            doi: body.doi,
            url: body.url,
            citekey: body.citekey,
        },
    )
    .await?;
    Ok(Json(to_response(&state.pool, record).await?))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    // Needs to run while the chunk rows backing this source still exist,
    // since deleting the source row cascades and takes them with it.
    if let Err(err) = state.indexer.remove_source(&state.pool, &id).await {
        tracing::warn!(error = %err, source_id = %id, "chunk indexer failed to remove source");
    }
    let record = sources::delete(&state.pool, &id).await?;
    if let Some(file_path) = &record.file_path {
        let abs = state.files_dir.join(file_path);
        if let Err(err) = tokio::fs::remove_file(&abs).await {
            if err.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(error = %err, path = %abs.display(), "failed to remove source file");
            }
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /sources/{id}/reingest`: resets the source to `pending` and
/// re-runs extraction and chunking in the background.
pub async fn reingest(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<SourceResponse>> {
    sources::set_status(&state.pool, &id, "pending", None).await?;
    let record = sources::get(&state.pool, &id).await?;
    service::spawn_ingest(state.clone(), id);
    Ok(Json(to_response(&state.pool, record).await?))
}

pub async fn list_chunks(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<ChunkListQuery>,
) -> ApiResult<Json<Vec<ChunkResponse>>> {
    sources::get(&state.pool, &id).await?;
    let offset = query.offset.unwrap_or(0).max(0);
    let limit = query.limit.unwrap_or(100).clamp(1, 1000);
    let chunks = sources::list_chunks(&state.pool, &id, offset, limit).await?;
    Ok(Json(chunks.into_iter().map(Into::into).collect()))
}

pub async fn get_chunk(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<ChunkWithContextResponse>> {
    let chunk = sources::get_chunk(&state.pool, &id).await?;
    let source = sources::get(&state.pool, &chunk.source_id).await?;
    let (prev_chunk_id, next_chunk_id) = sources::chunk_neighbors(&state.pool, &chunk).await?;
    Ok(Json(ChunkWithContextResponse {
        source: ChunkSourceInfo {
            id: source.id,
            title: source.title,
            kind: source.kind,
        },
        chunk: chunk.into(),
        prev_chunk_id,
        next_chunk_id,
    }))
}

fn content_type_for_kind(kind: &str) -> &'static str {
    match kind {
        "pdf" => "application/pdf",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "markdown" => "text/markdown; charset=utf-8",
        "text" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// `GET /sources/{id}/file`: streams the originally uploaded file back,
/// for inline preview in the source panel.
pub async fn file(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let record = sources::get(&state.pool, &id).await?;
    let rel_path = record
        .file_path
        .ok_or_else(|| ApiError::NotFound("source has no stored file".into()))?;
    let abs_path = state.files_dir.join(&rel_path);
    let bytes = tokio::fs::read(&abs_path).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ApiError::NotFound("source file is missing on disk".into())
        } else {
            ApiError::Internal(anyhow::anyhow!(err))
        }
    })?;

    let content_type = content_type_for_kind(&record.kind);
    Ok((
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (header::CONTENT_DISPOSITION, "inline".to_string()),
        ],
        bytes,
    )
        .into_response())
}
