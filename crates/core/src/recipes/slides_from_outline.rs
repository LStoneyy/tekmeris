//! The `slides_from_outline` recipe: retrieves passages for a topic from
//! the project's sources (exactly the way `literature_review` does),
//! lets the model write a slide outline bound to those passages, and
//! sets that outline as a `.pptx` or Beamer deck.
//!
//! Every step emits [`AgentEvent::RecipeStep`] (running → done/failed/
//! skipped); the created asset is announced via [`AgentEvent::Asset`].
//! The result is a [`super::RecipeOutcome`], carrying the asset's
//! `(id, version)` for the route to link to the persisted assistant
//! message. The retrieved passages are attached as the message's
//! citations exactly like `literature_review` does, so the existing
//! citation chips work the same way.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use crate::db::projects::ProjectRecord;
use crate::db::sources as db_sources;
use crate::docs::outline::{outline_json_schema, OutlineSlide, SlideOutline};
use crate::docs::service::{self, ServiceError};
use crate::docs::templates;
use crate::harness::agent::{AgentEvent, TurnOutcome, TurnStatus};
use crate::harness::citations::{normalize_citations, CitationEntry, CitationRegistry};
use crate::llm::probe::ModelCapabilities;
use crate::llm::LlmProvider;
use crate::state::AppState;

use super::literature_review::{retrieve_passages, wrap_excerpts};
use super::{decide, RecipeError, RecipeOutcome, MODEL_UNREACHABLE};

pub const RECIPE_ID: &str = "slides_from_outline";

const STEP_IDS: [&str; 3] = ["passages", "outline", "slides"];
const STEP_LABELS: [&str; 3] = ["Passagen suchen", "Gliederung schreiben", "Folien erzeugen"];

const MIN_SLIDES: usize = 3;
const MAX_SLIDES: usize = 20;
const DEFAULT_SLIDES: u8 = 8;
const MAX_BULLETS_PER_SLIDE: usize = 5;
const MAX_PASSAGES: usize = 12;
const MAX_PASSAGES_PER_SOURCE: usize = 3;

/// How long the `passages` step may spend retrieving before it gives up
/// and continues with whatever it already found.
pub const DEFAULT_RETRIEVE_DEADLINE: Duration = Duration::from_secs(60);
/// How long [`run`] polls an asset version for leaving `rendering`, and
/// how often. Exposed on [`SlidesFromOutlineDeps`] so tests can shorten
/// both drastically.
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(500);
pub const DEFAULT_POLL_DEADLINE: Duration = Duration::from_secs(240);

#[derive(Debug, Clone, Deserialize)]
pub struct SlidesFromOutlineRequest {
    pub topic: String,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub slides: Option<u8>,
}

pub struct SlidesFromOutlineDeps {
    pub state: AppState,
    pub provider: Arc<dyn LlmProvider>,
    pub model_name: String,
    pub capabilities: Option<ModelCapabilities>,
    pub project: ProjectRecord,
    pub seeded_citations: Vec<CitationEntry>,
    pub retrieve_deadline: Duration,
    pub poll_interval: Duration,
    pub poll_deadline: Duration,
}

async fn emit(
    events: &tokio::sync::mpsc::Sender<AgentEvent>,
    index: usize,
    status: &str,
    detail: Option<String>,
) {
    let _ = events
        .send(AgentEvent::RecipeStep {
            recipe: RECIPE_ID.to_string(),
            step: STEP_IDS[index].to_string(),
            index,
            total: STEP_IDS.len(),
            status: status.to_string(),
            detail,
        })
        .await;
}

async fn emit_skipped(events: &tokio::sync::mpsc::Sender<AgentEvent>, from_index: usize) {
    for index in from_index..STEP_IDS.len() {
        emit(events, index, "skipped", None).await;
    }
}

fn empty_outcome(status: TurnStatus) -> RecipeOutcome {
    RecipeOutcome {
        turn: TurnOutcome {
            content: String::new(),
            reasoning: String::new(),
            tool_runs: Vec::new(),
            citations: Vec::new(),
            used_labels: Vec::new(),
            unknown_labels: Vec::new(),
            status,
            verification: None,
        },
        created_assets: Vec::new(),
    }
}

async fn fail_model_unreachable(
    events: &tokio::sync::mpsc::Sender<AgentEvent>,
    step_index: usize,
    error: &RecipeError,
) -> RecipeOutcome {
    let message = format!("{MODEL_UNREACHABLE} {error}");
    emit(events, step_index, "failed", Some(message.clone())).await;
    emit_skipped(events, step_index + 1).await;
    empty_outcome(TurnStatus::Failed(message))
}

fn passages_prompt_block(collected: &[(CitationEntry, String)]) -> String {
    collected
        .iter()
        .map(|(entry, text)| {
            let location = match (entry.page_from, entry.page_to) {
                (Some(from), Some(to)) if from != to => format!(", S. {from}-{to}"),
                (Some(from), _) => format!(", S. {from}"),
                _ => String::new(),
            };
            format!(
                "[{}] {}{}: {}",
                entry.label, entry.source_title, location, text
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[allow(clippy::too_many_arguments)]
async fn plan_outline(
    provider: &Arc<dyn LlmProvider>,
    model: &str,
    capabilities: Option<&ModelCapabilities>,
    topic: &str,
    requested_slides: u8,
    labels: &[String],
    passages_block: &str,
    extra_instruction: Option<&str>,
) -> Result<SlideOutline, RecipeError> {
    let system = "Du schreibst die Gliederung für einen Foliensatz. Antworte in der Sprache des \
                  Themas und ausschließlich mit JSON passend zum vorgegebenen Schema.";
    let labels_list = if labels.is_empty() {
        "keine".to_string()
    } else {
        labels.join(", ")
    };
    let mut user = format!(
        "Thema: {topic}\n\
         Erstelle die Titel-/Untertiteldaten und genau {requested_slides} Inhaltsfolien. Jede \
         Folie bekommt höchstens {MAX_BULLETS_PER_SLIDE} kurze Stichpunkte, Sprechernotizen (1-3 \
         Sätze) und - falls zutreffend - `source_refs` ausschließlich aus dieser Liste: \
         {labels_list}. Erfinde keine weiteren Label.\n\n{}",
        wrap_excerpts(passages_block)
    );
    if let Some(extra) = extra_instruction {
        user.push_str("\n\n");
        user.push_str(extra);
    }
    decide(
        provider,
        model,
        capabilities,
        system,
        &user,
        &outline_json_schema(),
    )
    .await
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    text.chars().take(max_chars).collect()
}

/// Drops `source_refs` the model invented, and clamps every text field to
/// the limits [`crate::docs::outline::SlideOutline::validate`] enforces
/// (plus the recipe's own tighter bullet cap), so a validation failure
/// afterward can only ever be about structure (slide count, empty
/// titles), never length.
fn sanitize_outline(mut outline: SlideOutline, known_labels: &HashSet<String>) -> SlideOutline {
    use crate::docs::outline::{MAX_BULLET_CHARS, MAX_NOTES_CHARS, MAX_TITLE_CHARS};

    outline.title = truncate_chars(outline.title.trim(), MAX_TITLE_CHARS);
    outline.subtitle = outline
        .subtitle
        .map(|s| truncate_chars(s.trim(), MAX_TITLE_CHARS))
        .filter(|s| !s.is_empty());

    for slide in &mut outline.slides {
        slide.title = truncate_chars(slide.title.trim(), MAX_TITLE_CHARS);
        slide.key_message = slide
            .key_message
            .take()
            .map(|s| truncate_chars(s.trim(), MAX_BULLET_CHARS))
            .filter(|s| !s.is_empty());
        slide.bullets.truncate(MAX_BULLETS_PER_SLIDE);
        slide.bullets = slide
            .bullets
            .iter()
            .map(|b| truncate_chars(b.trim(), MAX_BULLET_CHARS))
            .collect();
        slide.source_refs = slide
            .source_refs
            .iter()
            .filter(|r| known_labels.contains(r.as_str()))
            .cloned()
            .collect();
        slide.notes = slide
            .notes
            .take()
            .map(|s| truncate_chars(s.trim(), MAX_NOTES_CHARS))
            .filter(|s| !s.is_empty());
    }
    outline
}

fn slide_line(index: usize, slide: &OutlineSlide) -> String {
    let labels = slide
        .source_refs
        .iter()
        .map(|r| format!("[{r}]"))
        .collect::<Vec<_>>()
        .join("");
    if labels.is_empty() {
        format!("{}. {}", index + 1, slide.title)
    } else {
        format!("{}. {} {}", index + 1, slide.title, labels)
    }
}

pub async fn run(
    deps: SlidesFromOutlineDeps,
    request: SlidesFromOutlineRequest,
    events: tokio::sync::mpsc::Sender<AgentEvent>,
    cancel: CancellationToken,
) -> RecipeOutcome {
    let SlidesFromOutlineDeps {
        state,
        provider,
        model_name,
        capabilities,
        project,
        seeded_citations,
        retrieve_deadline,
        poll_interval,
        poll_deadline,
    } = deps;

    let topic = request.topic.trim().to_string();
    let requested_slides = request
        .slides
        .unwrap_or(DEFAULT_SLIDES)
        .clamp(MIN_SLIDES as u8, MAX_SLIDES as u8);
    let use_beamer = matches!(request.format.as_deref(), Some("beamer"));

    let citations = AsyncMutex::new(CitationRegistry::seeded(seeded_citations));

    if cancel.is_cancelled() {
        return empty_outcome(TurnStatus::Cancelled);
    }

    // Step 1: passages
    emit(&events, 0, "running", Some(STEP_LABELS[0].to_string())).await;
    let all_sources = match db_sources::list_for_project(&state.pool, &project.id).await {
        Ok(sources) => sources,
        Err(err) => {
            let message = format!("Datenbankfehler: {err}");
            emit(&events, 0, "failed", Some(message.clone())).await;
            emit_skipped(&events, 1).await;
            return empty_outcome(TurnStatus::Failed(message));
        }
    };
    let source_ids: Vec<String> = all_sources
        .iter()
        .filter(|s| s.status == "ready")
        .map(|s| s.id.clone())
        .collect();

    let retrieved = retrieve_passages(
        &state,
        &project.id,
        &source_ids,
        std::slice::from_ref(&topic),
        &citations,
        retrieve_deadline,
        MAX_PASSAGES,
        MAX_PASSAGES_PER_SOURCE,
        &cancel,
    )
    .await;
    if retrieved.cancelled {
        return empty_outcome(TurnStatus::Cancelled);
    }
    let collected = retrieved.collected;
    let source_count = collected
        .iter()
        .map(|(entry, _)| entry.source_id.clone())
        .collect::<HashSet<_>>()
        .len();
    emit(
        &events,
        0,
        "done",
        Some(format!(
            "{} Textstellen aus {} Quellen{}",
            collected.len(),
            source_count,
            if retrieved.timed_out {
                ", Zeitlimit erreicht, mit bisherigem Ergebnis fortgesetzt"
            } else {
                ""
            }
        )),
    )
    .await;

    if cancel.is_cancelled() {
        return empty_outcome(TurnStatus::Cancelled);
    }

    // Step 2: outline
    emit(&events, 1, "running", Some(STEP_LABELS[1].to_string())).await;
    let labels: Vec<String> = collected.iter().map(|(e, _)| e.label.clone()).collect();
    let known_labels: HashSet<String> = labels.iter().cloned().collect();
    let passages_block = passages_prompt_block(&collected);

    let first_attempt = plan_outline(
        &provider,
        &model_name,
        capabilities.as_ref(),
        &topic,
        requested_slides,
        &labels,
        &passages_block,
        None,
    )
    .await;
    let mut outline = match first_attempt {
        Ok(outline) => sanitize_outline(outline, &known_labels),
        Err(err) => return fail_model_unreachable(&events, 1, &err).await,
    };

    if let Err(validation_error) = outline.validate() {
        let retry = plan_outline(
            &provider,
            &model_name,
            capabilities.as_ref(),
            &topic,
            requested_slides,
            &labels,
            &passages_block,
            Some(&format!(
                "Die vorige Antwort war ungültig: {validation_error} Antworte erneut, diesmal \
                 gültig."
            )),
        )
        .await;
        outline = match retry {
            Ok(outline) => sanitize_outline(outline, &known_labels),
            Err(err) => return fail_model_unreachable(&events, 1, &err).await,
        };
        if let Err(validation_error) = outline.validate() {
            let message = format!(
                "Die Gliederung war auch nach einem erneuten Versuch ungültig: {validation_error}"
            );
            emit(&events, 1, "failed", Some(message.clone())).await;
            emit_skipped(&events, 2).await;
            return empty_outcome(TurnStatus::Failed(message));
        }
    }

    emit(
        &events,
        1,
        "done",
        Some(format!("{} Folien geplant", outline.slides.len())),
    )
    .await;

    if cancel.is_cancelled() {
        return empty_outcome(TurnStatus::Cancelled);
    }

    // Step 3: slides
    emit(&events, 2, "running", Some(STEP_LABELS[2].to_string())).await;
    let created = if use_beamer {
        let source = templates::beamer_from_outline(&outline, true);
        service::create_latex_asset(&state, &project.id, &outline.title, &source, None).await
    } else {
        service::create_pptx_asset(&state, &project.id, &outline.title, &outline, None).await
    };
    let created = match created {
        Ok(created) => created,
        Err(err) => {
            let message = format!(
                "Dokument konnte nicht angelegt werden: {}",
                service_error_message(&err)
            );
            emit(&events, 2, "failed", Some(message.clone())).await;
            return empty_outcome(TurnStatus::Failed(message));
        }
    };

    let _ = events
        .send(AgentEvent::Asset {
            asset_id: created.asset.id.clone(),
            version: created.version.version,
            kind: created.asset.kind.clone(),
            title: created.asset.title.clone(),
            status: created.version.status.clone(),
        })
        .await;

    let final_version = super::wait_for_asset_version(
        &state,
        &created.asset.id,
        created.version.version,
        poll_interval,
        poll_deadline,
        &cancel,
    )
    .await;
    let final_version = match final_version {
        Some(version) => version,
        None => return empty_outcome(TurnStatus::Cancelled),
    };
    emit(
        &events,
        2,
        "done",
        Some(format!("Status: {}", final_version.status)),
    )
    .await;

    let mut content = format!("# {}\n\n", outline.title);
    for (index, slide) in outline.slides.iter().enumerate() {
        content.push_str(&slide_line(index, slide));
        content.push('\n');
    }
    content.push('\n');
    match final_version.status.as_str() {
        "ready" => content.push_str(&format!(
            "Die Folien liegen als Dokument »{}« im Projekt.",
            outline.title
        )),
        _ => {
            let reason = final_version
                .error
                .clone()
                .unwrap_or_else(|| "unbekannter Fehler".to_string());
            content.push_str(&format!(
                "Das Dokument konnte nicht gesetzt werden: {reason}"
            ));
        }
    }

    let (used_labels, unknown_labels, entries) = {
        let registry = citations.lock().await;
        let normalized = normalize_citations(&content, &registry);
        (normalized.used, normalized.unknown, registry.entries())
    };

    RecipeOutcome {
        turn: TurnOutcome {
            content,
            reasoning: String::new(),
            tool_runs: Vec::new(),
            citations: entries,
            used_labels,
            unknown_labels,
            status: TurnStatus::Completed,
            verification: None,
        },
        created_assets: vec![(created.asset.id, created.version.version)],
    }
}

fn service_error_message(err: &ServiceError) -> String {
    err.to_string()
}
