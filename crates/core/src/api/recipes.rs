//! Recipe routes: listing the recipes the UI can offer, and running the
//! `literature_review` recipe for a chat. The run route streams exactly
//! the way `POST /chats/{id}/messages` does - a spawned task that
//! survives a client disconnect, a `running_turns` guard, a panic guard,
//! and a terminal `done`/`error` event - so that machinery is shared via
//! `crate::api::util` and `crate::api::messages` rather than duplicated.

use std::convert::Infallible;

use axum::extract::{Path, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use futures::FutureExt;
use futures_util::Stream;
use serde::Serialize;
use serde_json::{json, Value};

use crate::api::messages::MessageResponse;
use crate::api::util::{
    link_created_assets, persist_assistant_message, persist_tool_runs, sse_event, RunningTurnGuard,
};
use crate::db::{chats, messages, models, new_id, projects, providers};
use crate::error::{ApiError, ApiResult};
use crate::harness::agent::{AgentEvent, FastModel, TurnStatus};
use crate::llm::probe::ModelCapabilities;
use crate::recipes::invoice_items_research::{
    self, InvoiceItemsResearchDeps, InvoiceItemsResearchRequest,
};
use crate::recipes::literature_review::{self, LiteratureReviewDeps, LiteratureReviewRequest};
use crate::recipes::slides_from_outline::{self, SlidesFromOutlineDeps, SlidesFromOutlineRequest};
use crate::recipes::thesis_scaffold::{self, ThesisScaffoldDeps, ThesisScaffoldRequest};
use crate::recipes::RecipeOutcome;
use crate::state::AppState;

#[derive(Debug, Clone, Serialize)]
pub struct RecipeInfo {
    pub id: String,
    pub title: String,
    pub description: String,
    pub modes: Vec<String>,
    pub input_schema: Value,
}

/// `GET /api/recipes`: every recipe the UI can offer, with enough of an
/// input schema to build a form from.
pub async fn list(State(_state): State<AppState>) -> Json<Vec<RecipeInfo>> {
    Json(vec![
        RecipeInfo {
            id: literature_review::RECIPE_ID.to_string(),
            title: "Literaturrecherche".to_string(),
            description:
                "Sucht, wählt und importiert Literatur zu einem Thema und verdichtet sie zu \
                 einem belegten, zitierfähigen Forschungsstand."
                    .to_string(),
            modes: vec!["research".to_string()],
            input_schema: json!({
                "type": "object",
                "properties": {
                    "topic": { "type": "string" },
                    "max_sources": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 10,
                        "default": 6
                    },
                    "use_literature": { "type": "boolean", "default": true },
                    "use_zotero": { "type": "boolean", "default": true }
                },
                "required": ["topic"]
            }),
        },
        RecipeInfo {
            id: thesis_scaffold::RECIPE_ID.to_string(),
            title: "Hausarbeits-Gerüst".to_string(),
            description:
                "Entwirft eine Gliederung für eine Hausarbeit und setzt sie als LaTeX-Gerüst mit \
                 Literaturverweisen."
                    .to_string(),
            modes: vec!["write".to_string()],
            input_schema: json!({
                "type": "object",
                "properties": {
                    "topic": { "type": "string" },
                    "sections": {
                        "type": "integer",
                        "minimum": 3,
                        "maximum": 10,
                        "default": 5
                    },
                    "author": { "type": "string" }
                },
                "required": ["topic"]
            }),
        },
        RecipeInfo {
            id: slides_from_outline::RECIPE_ID.to_string(),
            title: "Folien aus Gliederung".to_string(),
            description:
                "Schreibt eine mit Quellen belegte Foliengliederung zu einem Thema und setzt sie \
                 als .pptx- oder Beamer-Foliensatz."
                    .to_string(),
            modes: vec!["write".to_string(), "learn".to_string()],
            input_schema: json!({
                "type": "object",
                "properties": {
                    "topic": { "type": "string" },
                    "format": {
                        "type": "string",
                        "enum": ["pptx", "beamer"],
                        "default": "pptx"
                    },
                    "slides": {
                        "type": "integer",
                        "minimum": 3,
                        "maximum": 20,
                        "default": 8
                    }
                },
                "required": ["topic"]
            }),
        },
        RecipeInfo {
            id: invoice_items_research::RECIPE_ID.to_string(),
            title: "Rechnungspositionen recherchieren".to_string(),
            description:
                "Stellt die einschlägigen Normen aus UStG und UStDV zu einem Rechnungsfall \
                 bereit und leitet daraus zulässige Positionen und Pflichtangaben ab."
                    .to_string(),
            modes: vec!["invoice".to_string(), "legal".to_string()],
            input_schema: json!({
                "type": "object",
                "properties": {
                    "service": { "type": "string", "minLength": 3, "maxLength": 500 },
                    "supply_kind": {
                        "type": "string",
                        "enum": ["service", "goods"],
                        "default": "service"
                    },
                    "customer": {
                        "type": "string",
                        "enum": [
                            "inland_business",
                            "inland_private",
                            "eu_business",
                            "eu_private",
                            "third_country"
                        ]
                    },
                    "tax_status": {
                        "type": "string",
                        "enum": ["kleinunternehmer", "regelbesteuerung"]
                    },
                    "notes": { "type": "string" }
                },
                "required": ["service", "customer", "tax_status"]
            }),
        },
    ])
}

/// Shared by every recipe route: persists the assistant message a
/// finished run produced (or sends an empty `done`/an `error`,
/// depending on [`TurnStatus`]), links any asset versions the recipe
/// created to that message, and attaches them to the message sent back
/// on the `done` event - the same shape `GET /chats/{id}/messages`
/// reports for the same message afterward.
async fn finish_recipe_run(
    pool: &sqlx::SqlitePool,
    chat_id: &str,
    model_id: &str,
    tx: &tokio::sync::mpsc::Sender<Event>,
    result: RecipeOutcome,
) {
    let RecipeOutcome {
        turn: outcome,
        created_assets,
    } = result;
    let has_partial = !outcome.content.trim().is_empty();

    match &outcome.status {
        TurnStatus::Completed | TurnStatus::StepLimit => {
            persist_and_send_done(pool, chat_id, model_id, &outcome, &created_assets, tx).await;
        }
        TurnStatus::Cancelled => {
            if has_partial {
                persist_and_send_done(pool, chat_id, model_id, &outcome, &created_assets, tx).await;
            } else {
                let _ = tx
                    .send(sse_event("done", json!({ "message": Value::Null })))
                    .await;
            }
        }
        TurnStatus::Failed(message) => {
            let _ = tx
                .send(sse_event(
                    "error",
                    json!({ "code": "provider_error", "message": message.clone() }),
                ))
                .await;
        }
    }
}

async fn persist_and_send_done(
    pool: &sqlx::SqlitePool,
    chat_id: &str,
    model_id: &str,
    outcome: &crate::harness::agent::TurnOutcome,
    created_assets: &[(String, i64)],
    tx: &tokio::sync::mpsc::Sender<Event>,
) {
    match persist_assistant_message(pool, chat_id, model_id, outcome).await {
        Ok(message) => {
            persist_tool_runs(pool, &message.id, &outcome.tool_runs).await;
            link_created_assets(pool, created_assets, &message.id).await;
            let mut response = MessageResponse::from(message);
            if let Err(err) =
                crate::api::messages::attach_assets(pool, std::slice::from_mut(&mut response)).await
            {
                tracing::warn!(error = %err, "failed to attach assets to recipe message response");
            }
            let _ = tx
                .send(sse_event("done", json!({ "message": response })))
                .await;
        }
        Err(db_err) => {
            let _ = tx
                .send(sse_event(
                    "error",
                    json!({ "code": "internal_error", "message": db_err.to_string() }),
                ))
                .await;
        }
    }
}

/// `POST /api/chats/{id}/recipes/literature_review`: runs the recipe for
/// `chat_id` and streams its progress (`recipe_step`, `delta`,
/// `citations`, `verifying`, `verification`, ...) over SSE, exactly like
/// a normal chat turn, ending in a terminal `done` or `error` event.
pub async fn literature_review(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Json(body): Json<LiteratureReviewRequest>,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let chat = chats::get(&state.pool, &chat_id).await?;
    let project = projects::get(&state.pool, &chat.project_id).await?;

    let topic = body.topic.trim().to_string();
    if topic.is_empty() {
        return Err(ApiError::UnprocessableEntity(
            "topic darf nicht leer sein".into(),
        ));
    }

    let model_id = project.main_model_id.clone().ok_or_else(|| {
        ApiError::UnprocessableEntity(
            "kein Sprachmodell konfiguriert: main_model_id des Projekts setzen".into(),
        )
    })?;
    let model = models::get(&state.pool, &model_id).await?;
    let provider_record = providers::get(&state.pool, &model.provider_id).await?;
    let provider = (state.provider_factory)(&provider_record);
    let capabilities: Option<ModelCapabilities> = model
        .capabilities
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok());

    let fast = match &project.fast_model_id {
        Some(fast_model_id) => {
            let fast_model = models::get(&state.pool, fast_model_id).await.ok();
            match fast_model {
                Some(fast_model) => {
                    let fast_provider_record = providers::get(&state.pool, &fast_model.provider_id)
                        .await
                        .ok();
                    fast_provider_record.map(|record| FastModel {
                        provider: (state.provider_factory)(&record),
                        model_name: fast_model.name.clone(),
                        capabilities: fast_model
                            .capabilities
                            .as_ref()
                            .and_then(|v| serde_json::from_value(v.clone()).ok()),
                    })
                }
                None => None,
            }
        }
        None => None,
    };

    let history = messages::list_for_chat(&state.pool, &chat_id).await?;
    let seeded_citations = crate::api::messages::seeded_citations_from(&history);

    let user_message = messages::create(
        &state.pool,
        &chat_id,
        "user",
        &format!("Literaturrecherche: {topic}"),
        None,
        None,
        None,
        None,
    )
    .await?;
    title_untitled_chat(&state, &chat_id, &user_message.content).await?;
    let user_message_response = MessageResponse::from(user_message);

    let cancel_token = tokio_util::sync::CancellationToken::new();
    {
        let mut guard = state
            .running_turns
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.contains_key(&chat_id) {
            return Err(ApiError::TurnInProgress);
        }
        guard.insert(chat_id.clone(), cancel_token.clone());
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel::<Event>(64);
    let running_turns = state.running_turns.clone();
    let pool = state.pool.clone();
    let model_id_owned = model.id.clone();
    let model_name = model.name.clone();
    let assistant_message_id = new_id();
    let state_for_run = state.clone();
    let project_for_run = project.clone();
    let input = LiteratureReviewRequest {
        topic: topic.clone(),
        ..body
    };
    let chat_id_for_task = chat_id.clone();

    tokio::spawn(async move {
        let _guard = RunningTurnGuard {
            chat_id: chat_id_for_task.clone(),
            map: running_turns,
        };

        let _ = tx
            .send(sse_event(
                "message_start",
                json!({
                    "user_message": user_message_response,
                    "assistant_message_id": assistant_message_id,
                }),
            ))
            .await;

        let (agent_tx, mut agent_rx) = tokio::sync::mpsc::channel::<AgentEvent>(64);
        let forward_tx = tx.clone();
        let forward_task = tokio::spawn(async move {
            while let Some(event) = agent_rx.recv().await {
                let name = event.sse_name();
                let payload = serde_json::to_value(&event).unwrap_or(Value::Null);
                let _ = forward_tx.send(sse_event(name, payload)).await;
            }
        });

        let deps = LiteratureReviewDeps {
            state: state_for_run,
            provider,
            model_name,
            capabilities,
            fast,
            project: project_for_run,
            seeded_citations,
            retrieve_deadline: literature_review::DEFAULT_RETRIEVE_DEADLINE,
        };

        let run_result = std::panic::AssertUnwindSafe(literature_review::run(
            deps,
            input,
            agent_tx,
            cancel_token,
        ))
        .catch_unwind()
        .await;
        let _ = forward_task.await;

        let outcome = match run_result {
            Ok(outcome) => outcome,
            Err(_panic) => {
                tracing::error!(chat_id = %chat_id_for_task, "literature_review recipe panicked");
                let _ = tx
                    .send(sse_event(
                        "error",
                        json!({
                            "code": "internal_error",
                            "message": "Beim Verarbeiten der Literaturrecherche ist ein unerwarteter Fehler aufgetreten.",
                        }),
                    ))
                    .await;
                return;
            }
        };

        finish_recipe_run(
            &pool,
            &chat_id_for_task,
            &model_id_owned,
            &tx,
            RecipeOutcome::from(outcome),
        )
        .await;
    });

    let stream = async_stream::stream! {
        while let Some(event) = rx.recv().await {
            yield Ok::<Event, Infallible>(event);
        }
    };

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

/// `POST /api/chats/{id}/recipes/thesis_scaffold`: runs the recipe for
/// `chat_id` and streams its progress the same way
/// [`literature_review`] does.
pub async fn thesis_scaffold(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Json(body): Json<ThesisScaffoldRequest>,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let chat = chats::get(&state.pool, &chat_id).await?;
    let project = projects::get(&state.pool, &chat.project_id).await?;

    let topic = body.topic.trim().to_string();
    if topic.is_empty() {
        return Err(ApiError::UnprocessableEntity(
            "topic darf nicht leer sein".into(),
        ));
    }

    let model_id = project.main_model_id.clone().ok_or_else(|| {
        ApiError::UnprocessableEntity(
            "kein Sprachmodell konfiguriert: main_model_id des Projekts setzen".into(),
        )
    })?;
    let model = models::get(&state.pool, &model_id).await?;
    let provider_record = providers::get(&state.pool, &model.provider_id).await?;
    let provider = (state.provider_factory)(&provider_record);
    let capabilities: Option<ModelCapabilities> = model
        .capabilities
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok());

    let user_message = messages::create(
        &state.pool,
        &chat_id,
        "user",
        &format!("Hausarbeits-Gerüst: {topic}"),
        None,
        None,
        None,
        None,
    )
    .await?;
    title_untitled_chat(&state, &chat_id, &user_message.content).await?;
    let user_message_response = MessageResponse::from(user_message);

    let cancel_token = tokio_util::sync::CancellationToken::new();
    {
        let mut guard = state
            .running_turns
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.contains_key(&chat_id) {
            return Err(ApiError::TurnInProgress);
        }
        guard.insert(chat_id.clone(), cancel_token.clone());
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel::<Event>(64);
    let running_turns = state.running_turns.clone();
    let pool = state.pool.clone();
    let model_id_owned = model.id.clone();
    let model_name = model.name.clone();
    let assistant_message_id = new_id();
    let state_for_run = state.clone();
    let project_for_run = project.clone();
    let input = ThesisScaffoldRequest {
        topic: topic.clone(),
        ..body
    };
    let chat_id_for_task = chat_id.clone();

    tokio::spawn(async move {
        let _guard = RunningTurnGuard {
            chat_id: chat_id_for_task.clone(),
            map: running_turns,
        };

        let _ = tx
            .send(sse_event(
                "message_start",
                json!({
                    "user_message": user_message_response,
                    "assistant_message_id": assistant_message_id,
                }),
            ))
            .await;

        let (agent_tx, mut agent_rx) = tokio::sync::mpsc::channel::<AgentEvent>(64);
        let forward_tx = tx.clone();
        let forward_task = tokio::spawn(async move {
            while let Some(event) = agent_rx.recv().await {
                let name = event.sse_name();
                let payload = serde_json::to_value(&event).unwrap_or(Value::Null);
                let _ = forward_tx.send(sse_event(name, payload)).await;
            }
        });

        let deps = ThesisScaffoldDeps {
            state: state_for_run,
            provider,
            model_name,
            capabilities,
            project: project_for_run,
            poll_interval: thesis_scaffold::DEFAULT_POLL_INTERVAL,
            poll_deadline: thesis_scaffold::DEFAULT_POLL_DEADLINE,
        };

        let run_result =
            std::panic::AssertUnwindSafe(thesis_scaffold::run(deps, input, agent_tx, cancel_token))
                .catch_unwind()
                .await;
        let _ = forward_task.await;

        let result = match run_result {
            Ok(result) => result,
            Err(_panic) => {
                tracing::error!(chat_id = %chat_id_for_task, "thesis_scaffold recipe panicked");
                let _ = tx
                    .send(sse_event(
                        "error",
                        json!({
                            "code": "internal_error",
                            "message": "Beim Erstellen des Hausarbeits-Gerüsts ist ein unerwarteter Fehler aufgetreten.",
                        }),
                    ))
                    .await;
                return;
            }
        };

        finish_recipe_run(&pool, &chat_id_for_task, &model_id_owned, &tx, result).await;
    });

    let stream = async_stream::stream! {
        while let Some(event) = rx.recv().await {
            yield Ok::<Event, Infallible>(event);
        }
    };

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

/// `POST /api/chats/{id}/recipes/slides_from_outline`: runs the recipe
/// for `chat_id` and streams its progress the same way
/// [`literature_review`] does.
pub async fn slides_from_outline(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Json(body): Json<SlidesFromOutlineRequest>,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let chat = chats::get(&state.pool, &chat_id).await?;
    let project = projects::get(&state.pool, &chat.project_id).await?;

    let topic = body.topic.trim().to_string();
    if topic.is_empty() {
        return Err(ApiError::UnprocessableEntity(
            "topic darf nicht leer sein".into(),
        ));
    }

    let model_id = project.main_model_id.clone().ok_or_else(|| {
        ApiError::UnprocessableEntity(
            "kein Sprachmodell konfiguriert: main_model_id des Projekts setzen".into(),
        )
    })?;
    let model = models::get(&state.pool, &model_id).await?;
    let provider_record = providers::get(&state.pool, &model.provider_id).await?;
    let provider = (state.provider_factory)(&provider_record);
    let capabilities: Option<ModelCapabilities> = model
        .capabilities
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok());

    let history = messages::list_for_chat(&state.pool, &chat_id).await?;
    let seeded_citations = crate::api::messages::seeded_citations_from(&history);

    let user_message = messages::create(
        &state.pool,
        &chat_id,
        "user",
        &format!("Folien aus Gliederung: {topic}"),
        None,
        None,
        None,
        None,
    )
    .await?;
    title_untitled_chat(&state, &chat_id, &user_message.content).await?;
    let user_message_response = MessageResponse::from(user_message);

    let cancel_token = tokio_util::sync::CancellationToken::new();
    {
        let mut guard = state
            .running_turns
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.contains_key(&chat_id) {
            return Err(ApiError::TurnInProgress);
        }
        guard.insert(chat_id.clone(), cancel_token.clone());
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel::<Event>(64);
    let running_turns = state.running_turns.clone();
    let pool = state.pool.clone();
    let model_id_owned = model.id.clone();
    let model_name = model.name.clone();
    let assistant_message_id = new_id();
    let state_for_run = state.clone();
    let project_for_run = project.clone();
    let input = SlidesFromOutlineRequest {
        topic: topic.clone(),
        ..body
    };
    let chat_id_for_task = chat_id.clone();

    tokio::spawn(async move {
        let _guard = RunningTurnGuard {
            chat_id: chat_id_for_task.clone(),
            map: running_turns,
        };

        let _ = tx
            .send(sse_event(
                "message_start",
                json!({
                    "user_message": user_message_response,
                    "assistant_message_id": assistant_message_id,
                }),
            ))
            .await;

        let (agent_tx, mut agent_rx) = tokio::sync::mpsc::channel::<AgentEvent>(64);
        let forward_tx = tx.clone();
        let forward_task = tokio::spawn(async move {
            while let Some(event) = agent_rx.recv().await {
                let name = event.sse_name();
                let payload = serde_json::to_value(&event).unwrap_or(Value::Null);
                let _ = forward_tx.send(sse_event(name, payload)).await;
            }
        });

        let deps = SlidesFromOutlineDeps {
            state: state_for_run,
            provider,
            model_name,
            capabilities,
            project: project_for_run,
            seeded_citations,
            retrieve_deadline: slides_from_outline::DEFAULT_RETRIEVE_DEADLINE,
            poll_interval: slides_from_outline::DEFAULT_POLL_INTERVAL,
            poll_deadline: slides_from_outline::DEFAULT_POLL_DEADLINE,
        };

        let run_result = std::panic::AssertUnwindSafe(slides_from_outline::run(
            deps,
            input,
            agent_tx,
            cancel_token,
        ))
        .catch_unwind()
        .await;
        let _ = forward_task.await;

        let result = match run_result {
            Ok(result) => result,
            Err(_panic) => {
                tracing::error!(chat_id = %chat_id_for_task, "slides_from_outline recipe panicked");
                let _ = tx
                    .send(sse_event(
                        "error",
                        json!({
                            "code": "internal_error",
                            "message": "Beim Erstellen der Folien ist ein unerwarteter Fehler aufgetreten.",
                        }),
                    ))
                    .await;
                return;
            }
        };

        finish_recipe_run(&pool, &chat_id_for_task, &model_id_owned, &tx, result).await;
    });

    let stream = async_stream::stream! {
        while let Some(event) = rx.recv().await {
            yield Ok::<Event, Infallible>(event);
        }
    };

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

/// `POST /api/chats/{id}/recipes/invoice_items_research`: runs the
/// recipe for `chat_id` and streams its progress the same way
/// [`literature_review`] does.
pub async fn invoice_items_research(
    State(state): State<AppState>,
    Path(chat_id): Path<String>,
    Json(body): Json<InvoiceItemsResearchRequest>,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let chat = chats::get(&state.pool, &chat_id).await?;
    let project = projects::get(&state.pool, &chat.project_id).await?;

    let service = body.service.trim().to_string();
    if service.chars().count() < 3 || service.chars().count() > 500 {
        return Err(ApiError::UnprocessableEntity(
            "service muss zwischen 3 und 500 Zeichen lang sein".into(),
        ));
    }

    let model_id = project.main_model_id.clone().ok_or_else(|| {
        ApiError::UnprocessableEntity(
            "kein Sprachmodell konfiguriert: main_model_id des Projekts setzen".into(),
        )
    })?;
    let model = models::get(&state.pool, &model_id).await?;
    let provider_record = providers::get(&state.pool, &model.provider_id).await?;
    let provider = (state.provider_factory)(&provider_record);
    let capabilities: Option<ModelCapabilities> = model
        .capabilities
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok());

    let history = messages::list_for_chat(&state.pool, &chat_id).await?;
    let seeded_citations = crate::api::messages::seeded_citations_from(&history);

    let user_message = messages::create(
        &state.pool,
        &chat_id,
        "user",
        &format!("Rechnungspositionen recherchieren: {service}"),
        None,
        None,
        None,
        None,
    )
    .await?;
    title_untitled_chat(&state, &chat_id, &user_message.content).await?;
    let user_message_response = MessageResponse::from(user_message);

    let cancel_token = tokio_util::sync::CancellationToken::new();
    {
        let mut guard = state
            .running_turns
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.contains_key(&chat_id) {
            return Err(ApiError::TurnInProgress);
        }
        guard.insert(chat_id.clone(), cancel_token.clone());
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel::<Event>(64);
    let running_turns = state.running_turns.clone();
    let pool = state.pool.clone();
    let model_id_owned = model.id.clone();
    let model_name = model.name.clone();
    let assistant_message_id = new_id();
    let state_for_run = state.clone();
    let project_for_run = project.clone();
    let input = InvoiceItemsResearchRequest {
        service: service.clone(),
        ..body
    };
    let chat_id_for_task = chat_id.clone();

    tokio::spawn(async move {
        let _guard = RunningTurnGuard {
            chat_id: chat_id_for_task.clone(),
            map: running_turns,
        };

        let _ = tx
            .send(sse_event(
                "message_start",
                json!({
                    "user_message": user_message_response,
                    "assistant_message_id": assistant_message_id,
                }),
            ))
            .await;

        let (agent_tx, mut agent_rx) = tokio::sync::mpsc::channel::<AgentEvent>(64);
        let forward_tx = tx.clone();
        let forward_task = tokio::spawn(async move {
            while let Some(event) = agent_rx.recv().await {
                let name = event.sse_name();
                let payload = serde_json::to_value(&event).unwrap_or(Value::Null);
                let _ = forward_tx.send(sse_event(name, payload)).await;
            }
        });

        let deps = InvoiceItemsResearchDeps {
            state: state_for_run,
            provider,
            model_name,
            capabilities,
            project: project_for_run,
            seeded_citations,
            retrieve_deadline: invoice_items_research::DEFAULT_RETRIEVE_DEADLINE,
        };

        let run_result = std::panic::AssertUnwindSafe(invoice_items_research::run(
            deps,
            input,
            agent_tx,
            cancel_token,
        ))
        .catch_unwind()
        .await;
        let _ = forward_task.await;

        let result = match run_result {
            Ok(result) => result,
            Err(_panic) => {
                tracing::error!(
                    chat_id = %chat_id_for_task,
                    "invoice_items_research recipe panicked"
                );
                let _ = tx
                    .send(sse_event(
                        "error",
                        json!({
                            "code": "internal_error",
                            "message": "Beim Recherchieren der Rechnungspositionen ist ein unerwarteter Fehler aufgetreten.",
                        }),
                    ))
                    .await;
                return;
            }
        };

        finish_recipe_run(&pool, &chat_id_for_task, &model_id_owned, &tx, result).await;
    });

    let stream = async_stream::stream! {
        while let Some(event) = rx.recv().await {
            yield Ok::<Event, Infallible>(event);
        }
    };

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}
/// A chat that starts with a recipe gets its title from the recipe's
/// request line, like a chat that starts with an ordinary message.
async fn title_untitled_chat(
    state: &AppState,
    chat_id: &str,
    content: &str,
) -> Result<(), ApiError> {
    let untitled = chats::get(&state.pool, chat_id)
        .await?
        .title
        .is_none_or(|title| title.trim().is_empty());
    if untitled {
        let title = crate::api::messages::derive_title(content);
        if !title.is_empty() {
            chats::set_title(&state.pool, chat_id, &title).await?;
        }
    }
    Ok(())
}
