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
use crate::api::util::{persist_assistant_message, persist_tool_runs, sse_event, RunningTurnGuard};
use crate::db::{chats, messages, models, new_id, projects, providers};
use crate::error::{ApiError, ApiResult};
use crate::harness::agent::{AgentEvent, FastModel, TurnStatus};
use crate::llm::probe::ModelCapabilities;
use crate::recipes::literature_review::{self, LiteratureReviewDeps, LiteratureReviewRequest};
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
    Json(vec![RecipeInfo {
        id: literature_review::RECIPE_ID.to_string(),
        title: "Literaturrecherche".to_string(),
        description:
            "Sucht, wählt und importiert Literatur zu einem Thema und verdichtet sie zu einem \
             belegten, zitierfähigen Forschungsstand."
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
    }])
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

        let has_partial = !outcome.content.trim().is_empty();

        match &outcome.status {
            TurnStatus::Completed | TurnStatus::StepLimit => {
                match persist_assistant_message(&pool, &chat_id_for_task, &model_id_owned, &outcome)
                    .await
                {
                    Ok(message) => {
                        persist_tool_runs(&pool, &message.id, &outcome.tool_runs).await;
                        let _ = tx
                            .send(sse_event(
                                "done",
                                json!({ "message": MessageResponse::from(message) }),
                            ))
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
            TurnStatus::Cancelled => {
                if has_partial {
                    match persist_assistant_message(
                        &pool,
                        &chat_id_for_task,
                        &model_id_owned,
                        &outcome,
                    )
                    .await
                    {
                        Ok(message) => {
                            persist_tool_runs(&pool, &message.id, &outcome.tool_runs).await;
                            let _ = tx
                                .send(sse_event(
                                    "done",
                                    json!({ "message": MessageResponse::from(message) }),
                                ))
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
    });

    let stream = async_stream::stream! {
        while let Some(event) = rx.recv().await {
            yield Ok::<Event, Infallible>(event);
        }
    };

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}
