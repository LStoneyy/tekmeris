//! The `thesis_scaffold` recipe: sights the project's bibliographic
//! sources, lets the model plan a section-by-section outline for a term
//! paper, and sets that outline as a LaTeX scaffold (KOMA `scrartcl`)
//! with each section carrying a short planning note, `\textcite{...}`
//! placeholders for the sources it should draw on, and a `% TODO`.
//!
//! Every step emits [`AgentEvent::RecipeStep`] (running → done/failed/
//! skipped); the created asset is announced via
//! [`AgentEvent::Asset`]. The result is a [`super::RecipeOutcome`],
//! carrying the asset's `(id, version)` for the route to link to the
//! persisted assistant message.

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::bibliography::{build_bib_sources, BibSource};
use crate::db::assets::AssetVersionRecord;
use crate::db::projects::ProjectRecord;
use crate::db::sources as db_sources;
use crate::docs::service::{self, ServiceError};
use crate::docs::templates;
use crate::harness::agent::{AgentEvent, TurnOutcome, TurnStatus};
use crate::llm::probe::ModelCapabilities;
use crate::llm::LlmProvider;
use crate::state::AppState;

use super::{decide, RecipeError, RecipeOutcome, MODEL_UNREACHABLE};

pub const RECIPE_ID: &str = "thesis_scaffold";

const STEP_IDS: [&str; 3] = ["sources", "outline", "document"];
const STEP_LABELS: [&str; 3] = ["Quellen sichten", "Gliederung entwerfen", "Dokument setzen"];

const MIN_SECTIONS: usize = 3;
const MAX_SECTIONS: usize = 10;
const DEFAULT_SECTIONS: u8 = 5;
const MAX_HEADING_CHARS: usize = 150;
const MAX_SUMMARY_CHARS: usize = 600;

/// How long [`run`] polls a LaTeX version for leaving `rendering`, and
/// how often. Exposed on [`ThesisScaffoldDeps`] so tests can shorten
/// both drastically.
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(500);
pub const DEFAULT_POLL_DEADLINE: Duration = Duration::from_secs(240);

#[derive(Debug, Clone, Deserialize)]
pub struct ThesisScaffoldRequest {
    pub topic: String,
    #[serde(default)]
    pub sections: Option<u8>,
    #[serde(default)]
    pub author: Option<String>,
}

pub struct ThesisScaffoldDeps {
    pub state: AppState,
    pub provider: Arc<dyn LlmProvider>,
    pub model_name: String,
    pub capabilities: Option<ModelCapabilities>,
    pub project: ProjectRecord,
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

#[derive(Debug, Deserialize)]
struct OutlineDecision {
    title: String,
    sections: Vec<SectionDecision>,
}

#[derive(Debug, Deserialize)]
struct SectionDecision {
    heading: String,
    summary: String,
    #[serde(default)]
    source_keys: Vec<String>,
}

fn outline_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "sections"],
        "properties": {
            "title": { "type": "string" },
            "sections": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["heading", "summary", "source_keys"],
                    "properties": {
                        "heading": { "type": "string" },
                        "summary": { "type": "string" },
                        "source_keys": { "type": "array", "items": { "type": "string" } }
                    }
                }
            }
        }
    })
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    text.chars().take(max_chars).collect()
}

fn format_author(source: &BibSource) -> String {
    if source.authors.is_empty() {
        return "Unbekannt".to_string();
    }
    source
        .authors
        .iter()
        .filter_map(|a| a.family.clone().or_else(|| a.given.clone()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn source_line(source: &BibSource) -> String {
    let author = format_author(source);
    let year = source
        .year
        .map(|y| y.to_string())
        .unwrap_or_else(|| "o. J.".to_string());
    format!("{}: {} ({}) {}", source.citekey, author, year, source.title)
}

async fn plan_outline(
    provider: &Arc<dyn LlmProvider>,
    model: &str,
    capabilities: Option<&ModelCapabilities>,
    topic: &str,
    requested_sections: u8,
    bib_sources: &[BibSource],
) -> Result<OutlineDecision, RecipeError> {
    let system = "Du entwirfst die Gliederung für eine deutschsprachige wissenschaftliche \
                  Hausarbeit. Antworte ausschließlich mit JSON passend zum vorgegebenen Schema.";
    let sources_block = if bib_sources.is_empty() {
        "Keine Quellen mit bibliografischen Angaben vorhanden.".to_string()
    } else {
        bib_sources
            .iter()
            .map(source_line)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let user = format!(
        "Thema: {topic}\n\
         Erstelle eine Gliederung mit genau {requested_sections} Abschnitten. Jeder Abschnitt \
         braucht eine kurze Überschrift, eine Zusammenfassung (1-3 Sätze) des geplanten Inhalts, \
         und in `source_keys` die Schlüssel der Quellen, die für diesen Abschnitt zentral sind. \
         Der Schlüssel ist der Text vor dem ersten Doppelpunkt jeder Zeile; übernimm ihn \
         unverändert. Ordne jede Quelle mindestens einem Abschnitt zu und verwende nur \
         Schlüssel aus der folgenden Liste.\n\nQuellen:\n{sources_block}"
    );
    decide(
        provider,
        model,
        capabilities,
        system,
        &user,
        &outline_schema(),
    )
    .await
}

/// Reduces a key to lowercase letters and digits for tolerant matching.
fn normalize_key(key: &str) -> String {
    key.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn clamp_sections(mut sections: Vec<SectionDecision>, topic: &str) -> Vec<SectionDecision> {
    if sections.is_empty() {
        sections.push(SectionDecision {
            heading: "Einleitung".to_string(),
            summary: format!("Führt in das Thema „{topic}“ ein."),
            source_keys: Vec::new(),
        });
    }
    if sections.len() > MAX_SECTIONS {
        sections.truncate(MAX_SECTIONS);
    }
    sections
}

fn final_content(
    title: &str,
    sections: &[(String, String, Vec<String>)],
    version: &AssetVersionRecord,
) -> String {
    let mut content = format!("# {title}\n\n");
    for (index, (heading, summary, _)) in sections.iter().enumerate() {
        content.push_str(&format!("{}. **{heading}** — {summary}\n", index + 1));
    }
    content.push('\n');
    match version.status.as_str() {
        "ready" => content.push_str(&format!("Das PDF liegt als Dokument »{title}« im Projekt.")),
        _ => {
            let reason = version
                .error
                .clone()
                .unwrap_or_else(|| "unbekannter Fehler".to_string());
            content.push_str(&format!(
                "Das Dokument konnte nicht gesetzt werden: {reason}"
            ));
        }
    }
    content
}

fn completed_outcome(content: String) -> TurnOutcome {
    TurnOutcome {
        content,
        reasoning: String::new(),
        tool_runs: Vec::new(),
        citations: Vec::new(),
        used_labels: Vec::new(),
        unknown_labels: Vec::new(),
        status: TurnStatus::Completed,
        verification: None,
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
    RecipeOutcome {
        turn: TurnOutcome {
            content: String::new(),
            reasoning: String::new(),
            tool_runs: Vec::new(),
            citations: Vec::new(),
            used_labels: Vec::new(),
            unknown_labels: Vec::new(),
            status: TurnStatus::Failed(message),
            verification: None,
        },
        created_assets: Vec::new(),
    }
}

fn cancelled_outcome() -> RecipeOutcome {
    RecipeOutcome {
        turn: TurnOutcome {
            content: String::new(),
            reasoning: String::new(),
            tool_runs: Vec::new(),
            citations: Vec::new(),
            used_labels: Vec::new(),
            unknown_labels: Vec::new(),
            status: TurnStatus::Cancelled,
            verification: None,
        },
        created_assets: Vec::new(),
    }
}

pub async fn run(
    deps: ThesisScaffoldDeps,
    request: ThesisScaffoldRequest,
    events: tokio::sync::mpsc::Sender<AgentEvent>,
    cancel: CancellationToken,
) -> RecipeOutcome {
    let ThesisScaffoldDeps {
        state,
        provider,
        model_name,
        capabilities,
        project,
        poll_interval,
        poll_deadline,
    } = deps;

    let topic = request.topic.trim().to_string();
    let requested_sections = request
        .sections
        .unwrap_or(DEFAULT_SECTIONS)
        .clamp(MIN_SECTIONS as u8, MAX_SECTIONS as u8);
    let author = request
        .author
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_string);

    if cancel.is_cancelled() {
        return cancelled_outcome();
    }

    // Step 1: sources
    emit(&events, 0, "running", Some(STEP_LABELS[0].to_string())).await;
    let all_sources = match db_sources::list_for_project(&state.pool, &project.id).await {
        Ok(sources) => sources,
        Err(err) => {
            let message = format!("Datenbankfehler: {err}");
            emit(&events, 0, "failed", Some(message.clone())).await;
            emit_skipped(&events, 1).await;
            return RecipeOutcome {
                turn: TurnOutcome {
                    content: String::new(),
                    reasoning: String::new(),
                    tool_runs: Vec::new(),
                    citations: Vec::new(),
                    used_labels: Vec::new(),
                    unknown_labels: Vec::new(),
                    status: TurnStatus::Failed(message),
                    verification: None,
                },
                created_assets: Vec::new(),
            };
        }
    };
    let bib_sources = build_bib_sources(&all_sources);
    emit(
        &events,
        0,
        "done",
        Some(if bib_sources.is_empty() {
            "keine Quellen mit bibliografischen Angaben".to_string()
        } else {
            format!(
                "{} Quellen mit bibliografischen Angaben gefunden",
                bib_sources.len()
            )
        }),
    )
    .await;

    if cancel.is_cancelled() {
        return cancelled_outcome();
    }

    // Step 2: outline
    emit(&events, 1, "running", Some(STEP_LABELS[1].to_string())).await;
    let decision = match plan_outline(
        &provider,
        &model_name,
        capabilities.as_ref(),
        &topic,
        requested_sections,
        &bib_sources,
    )
    .await
    {
        Ok(decision) => decision,
        Err(err) => return fail_model_unreachable(&events, 1, &err).await,
    };

    // Models tend to return keys with stray punctuation or different
    // casing, so matching is tolerant and maps back to the exact key.
    let known_keys: std::collections::HashMap<String, &str> = bib_sources
        .iter()
        .map(|s| (normalize_key(&s.citekey), s.citekey.as_str()))
        .collect();
    let sections: Vec<(String, String, Vec<String>)> = clamp_sections(decision.sections, &topic)
        .into_iter()
        .map(|s| {
            let heading = truncate_chars(s.heading.trim(), MAX_HEADING_CHARS);
            let summary = truncate_chars(s.summary.trim(), MAX_SUMMARY_CHARS);
            let keys: Vec<String> = s
                .source_keys
                .into_iter()
                .filter_map(|k| {
                    known_keys
                        .get(&normalize_key(&k))
                        .map(|key| key.to_string())
                })
                .fold(Vec::new(), |mut acc, key| {
                    if !acc.contains(&key) {
                        acc.push(key);
                    }
                    acc
                });
            (heading, summary, keys)
        })
        .collect();
    let title = if decision.title.trim().is_empty() {
        topic.clone()
    } else {
        decision.title.trim().to_string()
    };
    emit(
        &events,
        1,
        "done",
        Some(format!("{} Abschnitte geplant", sections.len())),
    )
    .await;

    if cancel.is_cancelled() {
        return cancelled_outcome();
    }

    // Step 3: document
    emit(&events, 2, "running", Some(STEP_LABELS[2].to_string())).await;
    let source = templates::thesis_scaffold_latex_detailed(
        &title,
        author.as_deref(),
        &sections,
        !bib_sources.is_empty(),
        true,
    );

    let created =
        match service::create_latex_asset(&state, &project.id, &title, &source, None).await {
            Ok(created) => created,
            Err(err) => {
                let message = format!(
                    "Dokument konnte nicht angelegt werden: {}",
                    service_error_message(&err)
                );
                emit(&events, 2, "failed", Some(message.clone())).await;
                return RecipeOutcome {
                    turn: TurnOutcome {
                        content: String::new(),
                        reasoning: String::new(),
                        tool_runs: Vec::new(),
                        citations: Vec::new(),
                        used_labels: Vec::new(),
                        unknown_labels: Vec::new(),
                        status: TurnStatus::Failed(message),
                        verification: None,
                    },
                    created_assets: Vec::new(),
                };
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
        None => return cancelled_outcome(),
    };

    emit(
        &events,
        2,
        "done",
        Some(format!("Status: {}", final_version.status)),
    )
    .await;

    let content = final_content(&title, &sections, &final_version);
    RecipeOutcome {
        turn: completed_outcome(content),
        created_assets: vec![(created.asset.id, created.version.version)],
    }
}

fn service_error_message(err: &ServiceError) -> String {
    err.to_string()
}

#[cfg(test)]
mod tests {
    use super::{normalize_key, outline_schema};

    #[test]
    fn outline_schema_is_strict_compliant() {
        crate::recipes::assert_strict_json_schema(&outline_schema());
    }

    #[test]
    fn keys_match_despite_case_and_punctuation() {
        assert_eq!(normalize_key("`Murray2025Meta`:"), "murray2025meta");
        assert_eq!(
            normalize_key(" [ewanmurray2025meta] "),
            "ewanmurray2025meta"
        );
        assert_ne!(normalize_key("murray2025"), normalize_key("murray2024"));
    }
}
