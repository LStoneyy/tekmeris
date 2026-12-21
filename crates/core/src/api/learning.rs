//! Notes, flashcards (with FSRS review) and quizzes, plus the
//! generation endpoints that create them from a project's sources.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::cards::{self, CardRecord, CardStats};
use crate::db::notes::{self, NoteRecord};
use crate::db::projects;
use crate::db::quizzes::{self, QuizRecord};
use crate::db::sources as db_sources;
use crate::error::{ApiError, ApiResult};
use crate::learning::fsrs::{self, Rating};
use crate::learning::generate::{self, GenerateError};
use crate::state::AppState;

impl From<GenerateError> for ApiError {
    fn from(err: GenerateError) -> Self {
        match err {
            GenerateError::NoChunks => ApiError::Conflict(err.to_string()),
            GenerateError::NoModel => ApiError::Conflict(err.to_string()),
            GenerateError::Llm(_) | GenerateError::InvalidResponse(_) => {
                ApiError::BadGateway(err.to_string())
            }
            GenerateError::Db(e) => ApiError::from(e),
        }
    }
}

// --- notes --------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct NoteResponse {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub source_id: Option<String>,
    pub source_refs: Value,
    pub created_at: String,
    pub updated_at: String,
}

impl From<NoteRecord> for NoteResponse {
    fn from(r: NoteRecord) -> Self {
        Self {
            id: r.id,
            project_id: r.project_id,
            kind: r.kind,
            title: r.title,
            body: r.body,
            source_id: r.source_id,
            source_refs: r.source_refs,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateNoteRequest {
    #[serde(default)]
    pub kind: Option<String>,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub source_refs: Option<Value>,
}

#[derive(Debug, Deserialize, Default)]
pub struct UpdateNoteRequest {
    pub title: Option<String>,
    pub body: Option<String>,
}

pub async fn list_notes(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> ApiResult<Json<Vec<NoteResponse>>> {
    projects::get(&state.pool, &project_id).await?;
    let records = notes::list_for_project(&state.pool, &project_id).await?;
    Ok(Json(records.into_iter().map(Into::into).collect()))
}

pub async fn create_note(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<CreateNoteRequest>,
) -> ApiResult<Json<NoteResponse>> {
    projects::get(&state.pool, &project_id).await?;
    let kind = body.kind.unwrap_or_else(|| "note".to_string());
    if kind != "note" && kind != "summary" {
        return Err(ApiError::BadRequest(
            "kind muss \"note\" oder \"summary\" sein".into(),
        ));
    }
    let refs = body.source_refs.unwrap_or_else(|| json!([]));
    let record = notes::create(
        &state.pool,
        &project_id,
        &kind,
        &body.title,
        &body.body,
        body.source_id.as_deref(),
        &refs,
    )
    .await?;
    Ok(Json(record.into()))
}

pub async fn get_note(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<NoteResponse>> {
    let record = notes::get(&state.pool, &id).await?;
    Ok(Json(record.into()))
}

pub async fn patch_note(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateNoteRequest>,
) -> ApiResult<Json<NoteResponse>> {
    let record = notes::update(
        &state.pool,
        &id,
        notes::NotePatch {
            title: body.title,
            body: body.body,
        },
    )
    .await?;
    Ok(Json(record.into()))
}

pub async fn delete_note(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    notes::delete(&state.pool, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- cards ----------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct CardResponse {
    pub id: String,
    pub project_id: String,
    pub front: String,
    pub back: String,
    pub source_refs: Value,
    pub fsrs_state: Value,
    pub due_at: String,
    pub suspended: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl From<CardRecord> for CardResponse {
    fn from(r: CardRecord) -> Self {
        Self {
            id: r.id,
            project_id: r.project_id,
            front: r.front,
            back: r.back,
            source_refs: r.source_refs,
            fsrs_state: r.fsrs_state,
            due_at: r.due_at,
            suspended: r.suspended,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateCardRequest {
    pub front: String,
    pub back: String,
    #[serde(default)]
    pub source_refs: Option<Value>,
}

#[derive(Debug, Deserialize, Default)]
pub struct UpdateCardRequest {
    pub front: Option<String>,
    pub back: Option<String>,
    pub suspended: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
pub struct CardsQuery {
    #[serde(default)]
    pub due: Option<bool>,
}

pub async fn list_cards(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Query(query): Query<CardsQuery>,
) -> ApiResult<Json<Vec<CardResponse>>> {
    projects::get(&state.pool, &project_id).await?;
    let due_before = if query.due.unwrap_or(false) {
        Some(Utc::now().to_rfc3339())
    } else {
        None
    };
    let records = cards::list_for_project(&state.pool, &project_id, due_before.as_deref()).await?;
    Ok(Json(records.into_iter().map(Into::into).collect()))
}

pub async fn create_card(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<CreateCardRequest>,
) -> ApiResult<Json<CardResponse>> {
    projects::get(&state.pool, &project_id).await?;
    let refs = body.source_refs.unwrap_or_else(|| json!([]));
    let state_json = serde_json::to_value(fsrs::initial_state()).unwrap_or_default();
    let due_at = Utc::now().to_rfc3339();
    let record = cards::create(
        &state.pool,
        &project_id,
        &body.front,
        &body.back,
        &refs,
        &state_json,
        &due_at,
    )
    .await?;
    Ok(Json(record.into()))
}

pub async fn get_card(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<CardResponse>> {
    let record = cards::get(&state.pool, &id).await?;
    Ok(Json(record.into()))
}

pub async fn patch_card(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateCardRequest>,
) -> ApiResult<Json<CardResponse>> {
    let record = cards::update(
        &state.pool,
        &id,
        cards::CardPatch {
            front: body.front,
            back: body.back,
            suspended: body.suspended,
        },
    )
    .await?;
    Ok(Json(record.into()))
}

pub async fn delete_card(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    cards::delete(&state.pool, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn card_stats(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> ApiResult<Json<CardStats>> {
    projects::get(&state.pool, &project_id).await?;
    let now = Utc::now().to_rfc3339();
    let stats = cards::stats(&state.pool, &project_id, &now).await?;
    Ok(Json(stats))
}

#[derive(Debug, Deserialize)]
pub struct ReviewRequest {
    pub rating: i64,
}

pub async fn review_card(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ReviewRequest>,
) -> ApiResult<Json<CardResponse>> {
    let rating = Rating::from_i64(body.rating)
        .ok_or_else(|| ApiError::BadRequest("rating muss zwischen 1 und 4 liegen".into()))?;
    let record = cards::get(&state.pool, &id).await?;
    let state_before: fsrs::CardState = serde_json::from_value(record.fsrs_state.clone())
        .map_err(|e| ApiError::Internal(anyhow::anyhow!(e)))?;
    let now = Utc::now();
    let (state_after, due) = fsrs::review(&state_before, rating, now);
    let state_after_json = serde_json::to_value(state_after).unwrap_or_default();
    let updated =
        cards::apply_review(&state.pool, &id, &state_after_json, &due.to_rfc3339()).await?;
    cards::create_review(
        &state.pool,
        &id,
        body.rating,
        &record.fsrs_state,
        &state_after_json,
    )
    .await?;
    Ok(Json(updated.into()))
}

#[derive(Debug, Serialize)]
pub struct PreviewResponse {
    pub again: String,
    pub hard: String,
    pub good: String,
    pub easy: String,
}

pub async fn preview_card(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<PreviewResponse>> {
    let record = cards::get(&state.pool, &id).await?;
    let card_state: fsrs::CardState = serde_json::from_value(record.fsrs_state)
        .map_err(|e| ApiError::Internal(anyhow::anyhow!(e)))?;
    let due = fsrs::preview(&card_state, Utc::now());
    Ok(Json(PreviewResponse {
        again: due[0].to_rfc3339(),
        hard: due[1].to_rfc3339(),
        good: due[2].to_rfc3339(),
        easy: due[3].to_rfc3339(),
    }))
}

// --- quizzes ----------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct QuizResponse {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub questions: Value,
    pub source_refs: Value,
    pub created_at: String,
}

impl From<QuizRecord> for QuizResponse {
    fn from(r: QuizRecord) -> Self {
        Self {
            id: r.id,
            project_id: r.project_id,
            title: r.title,
            questions: r.questions,
            source_refs: r.source_refs,
            created_at: r.created_at,
        }
    }
}

pub async fn list_quizzes(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> ApiResult<Json<Vec<QuizResponse>>> {
    projects::get(&state.pool, &project_id).await?;
    let records = quizzes::list_for_project(&state.pool, &project_id).await?;
    Ok(Json(records.into_iter().map(Into::into).collect()))
}

pub async fn get_quiz(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<QuizResponse>> {
    let record = quizzes::get(&state.pool, &id).await?;
    Ok(Json(record.into()))
}

pub async fn delete_quiz(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    quizzes::delete(&state.pool, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- generation ----------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct GenerateScopeRequest {
    pub source_id: String,
    #[serde(default)]
    pub section: Option<String>,
    #[serde(default)]
    pub page_from: Option<i64>,
    #[serde(default)]
    pub page_to: Option<i64>,
    #[serde(default)]
    pub count: Option<u32>,
}

async fn ready_source(
    state: &AppState,
    project_id: &str,
    source_id: &str,
) -> ApiResult<db_sources::SourceRecord> {
    let source = db_sources::get(&state.pool, source_id).await?;
    if source.project_id != project_id {
        return Err(ApiError::NotFound(
            "Quelle gehört nicht zu diesem Projekt".into(),
        ));
    }
    if source.status != "ready" {
        return Err(ApiError::Conflict(
            "Die Quelle ist noch nicht aufbereitet (kein fertiger Status \"ready\").".into(),
        ));
    }
    Ok(source)
}

pub async fn generate_summary(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<GenerateScopeRequest>,
) -> ApiResult<Json<NoteResponse>> {
    let project = projects::get(&state.pool, &project_id).await?;
    let source = ready_source(&state, &project_id, &body.source_id).await?;
    let outcome = generate::generate_summary(
        &state,
        &project,
        &source,
        body.section.as_deref(),
        body.page_from,
        body.page_to,
    )
    .await?;
    let _ = outcome.truncated;
    Ok(Json(outcome.note.into()))
}

#[derive(Debug, Serialize)]
pub struct FlashcardsResponse {
    pub cards: Vec<CardResponse>,
    pub requested: usize,
    pub created: usize,
    pub dropped: usize,
    pub truncated: bool,
}

pub async fn generate_flashcards(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<GenerateScopeRequest>,
) -> ApiResult<Json<FlashcardsResponse>> {
    let project = projects::get(&state.pool, &project_id).await?;
    let source = ready_source(&state, &project_id, &body.source_id).await?;
    let count = body.count.unwrap_or(10);
    if !(1..=30).contains(&count) {
        return Err(ApiError::BadRequest(
            "count muss zwischen 1 und 30 liegen".into(),
        ));
    }
    let outcome = generate::generate_flashcards(
        &state,
        &project,
        &source,
        count as usize,
        body.section.as_deref(),
        body.page_from,
        body.page_to,
    )
    .await?;
    Ok(Json(FlashcardsResponse {
        cards: outcome.cards.into_iter().map(Into::into).collect(),
        requested: outcome.requested,
        created: outcome.created,
        dropped: outcome.dropped,
        truncated: outcome.truncated,
    }))
}

#[derive(Debug, Serialize)]
pub struct QuizGenerateResponse {
    pub quiz: QuizResponse,
    pub requested: usize,
    pub created: usize,
    pub dropped: usize,
    pub truncated: bool,
}

pub async fn generate_quiz(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Json(body): Json<GenerateScopeRequest>,
) -> ApiResult<Json<QuizGenerateResponse>> {
    let project = projects::get(&state.pool, &project_id).await?;
    let source = ready_source(&state, &project_id, &body.source_id).await?;
    let count = body.count.unwrap_or(5);
    if !(1..=20).contains(&count) {
        return Err(ApiError::BadRequest(
            "count muss zwischen 1 und 20 liegen".into(),
        ));
    }
    let outcome = generate::generate_quiz(
        &state,
        &project,
        &source,
        count as usize,
        body.section.as_deref(),
        body.page_from,
        body.page_to,
    )
    .await?;
    Ok(Json(QuizGenerateResponse {
        quiz: outcome.quiz.into(),
        requested: outcome.requested,
        created: outcome.created,
        dropped: outcome.dropped,
        truncated: outcome.truncated,
    }))
}
