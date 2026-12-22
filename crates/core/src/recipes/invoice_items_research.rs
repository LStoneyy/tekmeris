//! The `invoice_items_research` recipe: for a described invoice case
//! (service or goods, customer group, tax status), makes sure the
//! project has UStG and UStDV as sources, deterministically picks the
//! Absätze that apply from a fixed rule table, adds a handful of
//! further passages from the project's own sources, optionally adds a
//! short web search for further reading, and lets the model derive the
//! allowed invoice positions and mandatory details bound only to those
//! passages.
//!
//! Every step emits [`AgentEvent::RecipeStep`] (running → done/failed/
//! skipped). The result is a [`TurnOutcome`], stored exactly like a
//! normal turn's final message; citations are attached exactly like
//! `slides_from_outline` does.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use crate::db::projects::ProjectRecord;
use crate::db::sources::{self as db_sources, ChunkRecord, SourceRecord};
use crate::harness::agent::{AgentEvent, TurnOutcome, TurnStatus};
use crate::harness::citations::{normalize_citations, CitationEntry, CitationRegistry};
use crate::legal::{find_law_source, import_law, ImportLawError};
use crate::llm::probe::ModelCapabilities;
use crate::llm::LlmProvider;
use crate::state::AppState;
use crate::web::search::SearchResult;

use super::literature_review::{retrieve_passages, wrap_excerpts};
use super::{decide, RecipeError, RecipeOutcome, MODEL_UNREACHABLE};

pub const RECIPE_ID: &str = "invoice_items_research";

const STEP_IDS: [&str; 4] = ["laws", "norms", "web", "analysis"];
const STEP_LABELS: [&str; 4] = [
    "Normen bereitstellen",
    "Normen auswählen",
    "Websuche",
    "Positionen und Pflichtangaben ableiten",
];

const UNREACHABLE_LAW_DB: &str = "Die Gesetzesdatenbank ist nicht erreichbar.";
const MAX_EXTRA_PASSAGES: usize = 4;
const MAX_EXTRA_PASSAGES_PER_SOURCE: usize = 4;
const MAX_WEB_RESULTS: usize = 3;

const MAX_POSITIONS: usize = 15;
const MAX_MANDATORY_DETAILS: usize = 25;
const MAX_NOTES: usize = 10;
const MAX_LABEL_CHARS: usize = 120;
const MAX_MEDIUM_CHARS: usize = 500;
const MAX_TEXT_CHARS: usize = 600;

pub const DEFAULT_RETRIEVE_DEADLINE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupplyKind {
    #[default]
    Service,
    Goods,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Customer {
    InlandBusiness,
    InlandPrivate,
    EuBusiness,
    EuPrivate,
    ThirdCountry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaxStatus {
    Kleinunternehmer,
    Regelbesteuerung,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InvoiceItemsResearchRequest {
    pub service: String,
    #[serde(default)]
    pub supply_kind: Option<SupplyKind>,
    pub customer: Customer,
    pub tax_status: TaxStatus,
    #[serde(default)]
    pub notes: Option<String>,
}

pub struct InvoiceItemsResearchDeps {
    pub state: AppState,
    pub provider: Arc<dyn LlmProvider>,
    pub model_name: String,
    pub capabilities: Option<ModelCapabilities>,
    pub project: ProjectRecord,
    pub seeded_citations: Vec<CitationEntry>,
    pub retrieve_deadline: Duration,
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

// --- step 2: the fixed norm rule table -----------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Need {
    /// Exact match on the chunk's `section`.
    Exact(String),
    /// A chunk whose `section` starts with `prefix` and whose text
    /// contains `needle` (used for `§ 4 UStG`, which bundles several
    /// kinds of tax-free deliveries under one paragraph).
    Contains(&'static str, &'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NormNeed {
    law_slug: &'static str,
    need: Need,
}

impl NormNeed {
    fn exact(law_slug: &'static str, designation: &str) -> Self {
        Self {
            law_slug,
            need: Need::Exact(designation.to_string()),
        }
    }

    fn contains(law_slug: &'static str, prefix: &'static str, needle: &'static str) -> Self {
        Self {
            law_slug,
            need: Need::Contains(prefix, needle),
        }
    }
}

const USTG: &str = "ustg_1980";
const USTDV: &str = "ustdv_1980";

/// The deterministic rule table: which Absätze apply to a given case,
/// identified purely by designation (never by free-text search). A
/// designation the imported law doesn't contain is simply skipped by the
/// caller, never an error.
fn required_norms(supply: SupplyKind, customer: Customer, tax: TaxStatus) -> Vec<NormNeed> {
    let mut needs = vec![
        NormNeed::exact(USTG, "§ 14 Abs. 1"),
        NormNeed::exact(USTG, "§ 14 Abs. 2"),
        NormNeed::exact(USTG, "§ 14 Abs. 4"),
        NormNeed::exact(USTDV, "§ 31 Abs. 1"),
        NormNeed::exact(USTDV, "§ 33"),
    ];

    match tax {
        TaxStatus::Kleinunternehmer => {
            needs.push(NormNeed::exact(USTG, "§ 19 Abs. 1"));
            needs.push(NormNeed::exact(USTDV, "§ 34a"));
        }
        TaxStatus::Regelbesteuerung => {
            needs.push(NormNeed::exact(USTG, "§ 12 Abs. 1"));
            needs.push(NormNeed::exact(USTG, "§ 12 Abs. 2"));
            needs.push(NormNeed::exact(USTG, "§ 13a Abs. 1"));
        }
    }

    match customer {
        Customer::EuBusiness => {
            needs.push(NormNeed::exact(USTG, "§ 14a Abs. 1"));
            match supply {
                SupplyKind::Service => {
                    // Recapitulative statement: services are Abs. 2,
                    // goods are Abs. 1.
                    needs.push(NormNeed::exact(USTG, "§ 18a Abs. 2"));
                    needs.push(NormNeed::exact(USTG, "§ 3a Abs. 2"));
                    needs.push(NormNeed::exact(USTG, "§ 13b Abs. 1"));
                    needs.push(NormNeed::exact(USTG, "§ 13b Abs. 5"));
                }
                SupplyKind::Goods => {
                    needs.push(NormNeed::exact(USTG, "§ 18a Abs. 1"));
                    needs.push(NormNeed::exact(USTG, "§ 6a Abs. 1"));
                    needs.push(NormNeed::contains(
                        USTG,
                        "§ 4",
                        "innergemeinschaftliche Lieferung",
                    ));
                    needs.push(NormNeed::exact(USTG, "§ 14a Abs. 3"));
                }
            }
        }
        Customer::EuPrivate => match supply {
            SupplyKind::Service => {
                needs.push(NormNeed::exact(USTG, "§ 3a Abs. 1"));
                needs.push(NormNeed::exact(USTG, "§ 3a Abs. 5"));
            }
            SupplyKind::Goods => {
                needs.push(NormNeed::exact(USTG, "§ 3c Abs. 1"));
            }
        },
        Customer::ThirdCountry => match supply {
            SupplyKind::Service => {
                needs.push(NormNeed::exact(USTG, "§ 3a Abs. 2"));
                needs.push(NormNeed::exact(USTG, "§ 3a Abs. 3"));
            }
            SupplyKind::Goods => {
                needs.push(NormNeed::exact(USTG, "§ 6 Abs. 1"));
                needs.push(NormNeed::contains(USTG, "§ 4", "Ausfuhrlieferung"));
            }
        },
        Customer::InlandBusiness | Customer::InlandPrivate => {}
    }

    needs
}

/// Finds the chunk `need` refers to among `chunks`, if the law actually
/// contains it.
fn find_chunk<'a>(chunks: &'a [ChunkRecord], need: &Need) -> Option<&'a ChunkRecord> {
    match need {
        Need::Exact(designation) => chunks
            .iter()
            .find(|c| c.section.as_deref() == Some(designation.as_str())),
        Need::Contains(prefix, needle) => chunks.iter().find(|c| {
            c.section
                .as_deref()
                .map(|s| s.starts_with(prefix))
                .unwrap_or(false)
                && c.text.contains(needle)
        }),
    }
}

/// Renders a citation entry's designation for the "Beleg" column: the
/// law's abbreviation plus its Absatz designation for a law source (e.g.
/// `"UStG § 14 Abs. 4"`), the source title plus section for anything
/// else that has a section, or just the source title.
fn designation_display(entry: &CitationEntry) -> String {
    match &entry.section {
        Some(section) if entry.source_kind == "law" => {
            let abbreviation = entry
                .source_title
                .split(" – ")
                .next()
                .unwrap_or(&entry.source_title);
            format!("{abbreviation} {section}")
        }
        Some(section) => format!("{} ({})", entry.source_title, section),
        None => entry.source_title.clone(),
    }
}

fn dedupe_preserve_order(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(item.clone()))
        .collect()
}

fn beleg_cell(refs: &[String], entries: &HashMap<String, CitationEntry>) -> String {
    let markers: String = refs.iter().map(|r| format!("[{r}]")).collect();
    let designations = dedupe_preserve_order(
        refs.iter()
            .filter_map(|r| entries.get(r))
            .map(designation_display)
            .collect(),
    );
    if designations.is_empty() {
        markers
    } else {
        format!("{markers} {}", designations.join(", "))
    }
}

fn supply_kind_wording(supply: SupplyKind) -> &'static str {
    match supply {
        SupplyKind::Service => "Dienstleistung",
        SupplyKind::Goods => "Lieferung",
    }
}

fn customer_wording(customer: Customer) -> &'static str {
    match customer {
        Customer::InlandBusiness => "Inland, Unternehmer",
        Customer::InlandPrivate => "Inland, Privatperson",
        Customer::EuBusiness => "EU, Unternehmer",
        Customer::EuPrivate => "EU, Privatperson",
        Customer::ThirdCountry => "Drittland",
    }
}

fn tax_status_wording(tax: TaxStatus) -> &'static str {
    match tax {
        TaxStatus::Kleinunternehmer => "Kleinunternehmer",
        TaxStatus::Regelbesteuerung => "Regelbesteuerung",
    }
}

// --- step 4: the model's decision -----------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
struct AnalysisDecision {
    #[serde(default)]
    positions: Vec<PositionDraft>,
    // Required on purpose: a reply in some other structure must fail to
    // parse and be asked for again, not read as "no details".
    mandatory_details: Vec<MandatoryDraft>,
    #[serde(default)]
    notes: Vec<NoteDraft>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PositionDraft {
    #[serde(default)]
    label: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    tax_treatment: String,
    #[serde(default)]
    refs: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct MandatoryDraft {
    #[serde(default)]
    label: String,
    #[serde(default)]
    explanation: String,
    #[serde(default)]
    refs: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct NoteDraft {
    #[serde(default)]
    text: String,
    #[serde(default)]
    refs: Vec<String>,
}

#[derive(Debug, Clone, Default)]
struct Sanitized {
    positions: Vec<PositionDraft>,
    mandatory_details: Vec<MandatoryDraft>,
    notes: Vec<NoteDraft>,
    /// How many entries (across all three lists) were dropped because,
    /// after unknown refs were removed, nothing valid was left.
    removed: usize,
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    text.chars().take(max_chars).collect()
}

/// Pulls every citation label (`S` followed by digits) out of one
/// reference as the model wrote it. Models rarely return the bare label:
/// `[S3]`, `S3 (UStG § 14 Abs. 4)` and `S1, S2` in a single string all
/// occur.
fn labels_in(reference: &str) -> Vec<String> {
    let chars: Vec<char> = reference.chars().collect();
    let mut labels = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let starts_label = (chars[i] == 'S' || chars[i] == 's')
            && (i == 0 || !chars[i - 1].is_alphanumeric())
            && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit());
        if starts_label {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if chars.get(j).is_none_or(|c| !c.is_alphanumeric()) {
                let digits: String = chars[i + 1..j].iter().collect();
                labels.push(format!("S{digits}"));
            }
            i = j;
        } else {
            i += 1;
        }
    }
    labels
}

fn sanitize_refs(refs: &[String], known_labels: &HashSet<String>) -> Vec<String> {
    dedupe_preserve_order(
        refs.iter()
            .flat_map(|r| labels_in(r))
            .filter(|label| known_labels.contains(label.as_str()))
            .collect(),
    )
}

fn sanitize_analysis(decision: AnalysisDecision, known_labels: &HashSet<String>) -> Sanitized {
    let mut removed = 0usize;

    let mut positions = Vec::new();
    for mut p in decision.positions {
        p.refs = sanitize_refs(&p.refs, known_labels);
        if p.refs.is_empty() {
            removed += 1;
            continue;
        }
        p.label = truncate_chars(p.label.trim(), MAX_LABEL_CHARS);
        p.description = truncate_chars(p.description.trim(), MAX_MEDIUM_CHARS);
        p.tax_treatment = truncate_chars(p.tax_treatment.trim(), MAX_MEDIUM_CHARS);
        positions.push(p);
    }
    positions.truncate(MAX_POSITIONS);

    let mut mandatory_details = Vec::new();
    for mut m in decision.mandatory_details {
        m.refs = sanitize_refs(&m.refs, known_labels);
        if m.refs.is_empty() {
            removed += 1;
            continue;
        }
        m.label = truncate_chars(m.label.trim(), MAX_LABEL_CHARS);
        m.explanation = truncate_chars(m.explanation.trim(), MAX_MEDIUM_CHARS);
        mandatory_details.push(m);
    }
    mandatory_details.truncate(MAX_MANDATORY_DETAILS);

    let mut notes = Vec::new();
    for mut n in decision.notes {
        n.refs = sanitize_refs(&n.refs, known_labels);
        if n.refs.is_empty() {
            removed += 1;
            continue;
        }
        n.text = truncate_chars(n.text.trim(), MAX_TEXT_CHARS);
        notes.push(n);
    }
    notes.truncate(MAX_NOTES);

    Sanitized {
        positions,
        mandatory_details,
        notes,
        removed,
    }
}

const ANALYSIS_SYSTEM_PROMPT: &str = "Du recherchierst Pflichtangaben und zulässige Positionen für Rechnungen, ausschließlich anhand der bereitgestellten Textstellen. Jede Position, jede Pflichtangabe und jeder Hinweis muss mindestens ein Label als Beleg nennen; nichts ohne Beleg in den Textstellen behaupten. Erfinde niemals ein Label. Du gibst keine Beratung zum Einzelfall. Antworte ausschließlich mit JSON passend zum vorgegebenen Schema.";

fn analysis_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "positions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "label": { "type": "string" },
                        "description": { "type": "string" },
                        "tax_treatment": { "type": "string" },
                        "refs": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["label", "description", "tax_treatment", "refs"]
                }
            },
            "mandatory_details": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "label": { "type": "string" },
                        "explanation": { "type": "string" },
                        "refs": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["label", "explanation", "refs"]
                }
            },
            "notes": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "text": { "type": "string" },
                        "refs": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["text", "refs"]
                }
            }
        },
        "required": ["positions", "mandatory_details", "notes"]
    })
}

fn passages_prompt_block(entries: &[(CitationEntry, String)]) -> String {
    entries
        .iter()
        .map(|(entry, text)| format!("[{}] {}: {}", entry.label, designation_display(entry), text))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn case_description(request: &InvoiceItemsResearchRequest, supply: SupplyKind) -> String {
    let mut description = format!(
        "Rechnungsstellung für: {}\nArt der Leistung: {}\nKunde: {}\nSteuerstatus: {}",
        request.service.trim(),
        supply_kind_wording(supply),
        customer_wording(request.customer),
        tax_status_wording(request.tax_status),
    );
    if let Some(notes) = request.notes.as_deref().map(str::trim) {
        if !notes.is_empty() {
            description.push_str(&format!(
                "\nHinweise der Nutzerin oder des Nutzers: {notes}"
            ));
        }
    }
    description
}

fn analysis_user_prompt(
    request: &InvoiceItemsResearchRequest,
    supply: SupplyKind,
    passages: &[(CitationEntry, String)],
    extra_instruction: Option<&str>,
) -> String {
    let mut user = format!(
        "{}\n\nLeite ausschließlich aus den folgenden Textstellen die zulässigen \
         Rechnungspositionen und die Pflichtangaben ab. Jeder Eintrag braucht mindestens ein \
         Label aus dieser Liste als `refs`: {}.\n\n{}",
        case_description(request, supply),
        passages
            .iter()
            .map(|(e, _)| e.label.clone())
            .collect::<Vec<_>>()
            .join(", "),
        wrap_excerpts(&passages_prompt_block(passages))
    );
    if let Some(extra) = extra_instruction {
        user.push('\n');
        user.push('\n');
        user.push_str(extra);
    }
    user
}

// --- the recipe itself ------------------------------------------------

/// Makes sure `slug` is imported as a `law` source of `project_id`,
/// reusing an already-imported one. The only error this returns is the
/// German "law database unreachable" message `run` surfaces verbatim;
/// database failures are propagated as [`RecipeError::Db`].
async fn ensure_law(state: &AppState, project_id: &str, slug: &str) -> Result<(), RecipeError> {
    if find_law_source(&state.pool, project_id, slug)
        .await
        .map_err(RecipeError::from)?
        .is_some()
    {
        return Ok(());
    }
    let doc = state
        .laws
        .fetch(slug)
        .await
        .map_err(|_| RecipeError::InvalidResponse(UNREACHABLE_LAW_DB.to_string()))?;
    import_law(state, project_id, &doc)
        .await
        .map_err(|err| match err {
            ImportLawError::Db(db_err) => RecipeError::Db(db_err),
            other => RecipeError::InvalidResponse(other.to_string()),
        })?;
    Ok(())
}

pub async fn run(
    deps: InvoiceItemsResearchDeps,
    request: InvoiceItemsResearchRequest,
    events: tokio::sync::mpsc::Sender<AgentEvent>,
    cancel: CancellationToken,
) -> RecipeOutcome {
    let InvoiceItemsResearchDeps {
        state,
        provider,
        model_name,
        capabilities,
        project,
        seeded_citations,
        retrieve_deadline,
    } = deps;

    let supply = request.supply_kind.unwrap_or_default();
    let citations = AsyncMutex::new(CitationRegistry::seeded(seeded_citations));

    if cancel.is_cancelled() {
        return empty_outcome(TurnStatus::Cancelled);
    }

    // Step 1: laws
    emit(&events, 0, "running", Some(STEP_LABELS[0].to_string())).await;
    for slug in [USTG, USTDV] {
        if let Err(err) = ensure_law(&state, &project.id, slug).await {
            let message = match &err {
                RecipeError::InvalidResponse(msg) => msg.clone(),
                other => other.to_string(),
            };
            emit(&events, 0, "failed", Some(message.clone())).await;
            emit_skipped(&events, 1).await;
            return empty_outcome(TurnStatus::Failed(message));
        }
    }
    emit(
        &events,
        0,
        "done",
        Some("UStG und UStDV stehen als Quellen bereit".to_string()),
    )
    .await;

    if cancel.is_cancelled() {
        return empty_outcome(TurnStatus::Cancelled);
    }

    // Step 2: norms
    emit(&events, 1, "running", Some(STEP_LABELS[1].to_string())).await;
    let needs = required_norms(supply, request.customer, request.tax_status);

    let mut law_cache: HashMap<&'static str, (SourceRecord, Vec<ChunkRecord>)> = HashMap::new();
    for need in &needs {
        if law_cache.contains_key(need.law_slug) {
            continue;
        }
        if let Ok(Some(source)) = find_law_source(&state.pool, &project.id, need.law_slug).await {
            let chunks = db_sources::list_chunks(&state.pool, &source.id, 0, 5000)
                .await
                .unwrap_or_default();
            law_cache.insert(need.law_slug, (source, chunks));
        }
    }

    let mut norm_entries: Vec<(CitationEntry, String)> = Vec::new();
    let mut seen_chunk_ids: HashSet<String> = HashSet::new();
    {
        let mut registry = citations.lock().await;
        for need in &needs {
            let Some((source, chunks)) = law_cache.get(need.law_slug) else {
                continue;
            };
            let Some(chunk) = find_chunk(chunks, &need.need) else {
                tracing::debug!(
                    law_slug = need.law_slug,
                    need = ?need.need,
                    "required designation not found in imported law, skipping"
                );
                continue;
            };
            if !seen_chunk_ids.insert(chunk.id.clone()) {
                continue;
            }
            let label = registry.label_for(&chunk.id, || CitationEntry {
                label: String::new(),
                chunk_id: chunk.id.clone(),
                source_id: source.id.clone(),
                source_title: source.title.clone(),
                source_kind: source.kind.clone(),
                page_from: chunk.page_from,
                page_to: chunk.page_to,
                section: chunk.section.clone(),
                url: source.url.clone(),
            });
            let entry = registry
                .get(&label)
                .cloned()
                .expect("just registered above");
            norm_entries.push((entry, chunk.text.clone()));
        }
    }

    let all_sources = match db_sources::list_for_project(&state.pool, &project.id).await {
        Ok(sources) => sources,
        Err(err) => {
            let message = format!("Datenbankfehler: {err}");
            emit(&events, 1, "failed", Some(message.clone())).await;
            emit_skipped(&events, 2).await;
            return empty_outcome(TurnStatus::Failed(message));
        }
    };
    let source_ids: Vec<String> = all_sources
        .iter()
        .filter(|s| s.status == "ready")
        .map(|s| s.id.clone())
        .collect();
    let extra_query = format!(
        "{} {}",
        request.service.trim(),
        request.notes.as_deref().unwrap_or("").trim()
    );

    let retrieved = retrieve_passages(
        &state,
        &project.id,
        &source_ids,
        std::slice::from_ref(&extra_query),
        &citations,
        retrieve_deadline,
        MAX_EXTRA_PASSAGES,
        MAX_EXTRA_PASSAGES_PER_SOURCE,
        &cancel,
    )
    .await;
    if retrieved.cancelled {
        return empty_outcome(TurnStatus::Cancelled);
    }
    let extra_entries: Vec<(CitationEntry, String)> = retrieved
        .collected
        .into_iter()
        .filter(|(entry, _)| !seen_chunk_ids.contains(&entry.chunk_id))
        .take(MAX_EXTRA_PASSAGES)
        .collect();

    emit(
        &events,
        1,
        "done",
        Some(format!(
            "{} Normabschnitte, {} weitere Textstellen",
            norm_entries.len(),
            extra_entries.len()
        )),
    )
    .await;

    if cancel.is_cancelled() {
        return empty_outcome(TurnStatus::Cancelled);
    }

    let mut passages = norm_entries;
    passages.extend(extra_entries);

    // Step 3: web (optional)
    emit(&events, 2, "running", Some(STEP_LABELS[2].to_string())).await;
    let web_results: Vec<SearchResult> = {
        let provider_result = match &state.search_override {
            Some(provider) => Ok(provider.clone()),
            None => {
                crate::web::search::resolve_search_provider(&state.pool, state.http_client.clone())
                    .await
                    .map_err(|e| e.to_string())
            }
        };
        match provider_result {
            Ok(search_provider) => {
                let query = format!(
                    "Rechnung Pflichtangaben {} {}",
                    tax_status_wording(request.tax_status),
                    customer_wording(request.customer)
                );
                match search_provider.search(&query, MAX_WEB_RESULTS).await {
                    Ok(results) => {
                        let capped: Vec<SearchResult> =
                            results.into_iter().take(MAX_WEB_RESULTS).collect();
                        emit(
                            &events,
                            2,
                            "done",
                            Some(format!("{} Treffer", capped.len())),
                        )
                        .await;
                        capped
                    }
                    Err(err) => {
                        emit(
                            &events,
                            2,
                            "skipped",
                            Some(format!("Websuche fehlgeschlagen: {err}")),
                        )
                        .await;
                        Vec::new()
                    }
                }
            }
            Err(_) => {
                emit(
                    &events,
                    2,
                    "skipped",
                    Some("Keine Websuche konfiguriert".to_string()),
                )
                .await;
                Vec::new()
            }
        }
    };

    if cancel.is_cancelled() {
        return empty_outcome(TurnStatus::Cancelled);
    }

    // Step 4: analysis
    emit(&events, 3, "running", Some(STEP_LABELS[3].to_string())).await;
    let known_labels: HashSet<String> = passages.iter().map(|(e, _)| e.label.clone()).collect();
    let entry_by_label: HashMap<String, CitationEntry> = passages
        .iter()
        .map(|(e, _)| (e.label.clone(), e.clone()))
        .collect();

    let user = analysis_user_prompt(&request, supply, &passages, None);
    let first_attempt = decide::<AnalysisDecision>(
        &provider,
        &model_name,
        capabilities.as_ref(),
        ANALYSIS_SYSTEM_PROMPT,
        &user,
        &analysis_schema(),
    )
    .await;
    let decision = match first_attempt {
        Ok(decision) => decision,
        Err(err) => return fail_model_unreachable(&events, 3, &err).await,
    };
    let mut sanitized = sanitize_analysis(decision, &known_labels);

    if sanitized.mandatory_details.is_empty() {
        let retry_user = analysis_user_prompt(
            &request,
            supply,
            &passages,
            Some(
                "Die vorige Antwort enthielt keine einzige Pflichtangabe mit gültigem Beleg. \
                 Nenne mindestens eine Pflichtangabe mit einem Beleg aus den Textstellen.",
            ),
        );
        let retry = decide::<AnalysisDecision>(
            &provider,
            &model_name,
            capabilities.as_ref(),
            ANALYSIS_SYSTEM_PROMPT,
            &retry_user,
            &analysis_schema(),
        )
        .await;
        let decision = match retry {
            Ok(decision) => decision,
            Err(err) => return fail_model_unreachable(&events, 3, &err).await,
        };
        tracing::debug!(?decision, "second analysis attempt");
        sanitized = sanitize_analysis(decision, &known_labels);
        if sanitized.mandatory_details.is_empty() {
            let message =
                "Es konnten keine Pflichtangaben aus den vorliegenden Normen und Textstellen abgeleitet werden.".to_string();
            emit(&events, 3, "failed", Some(message.clone())).await;
            return empty_outcome(TurnStatus::Failed(message));
        }
    }

    emit(
        &events,
        3,
        "done",
        Some(format!(
            "{} Positionen, {} Pflichtangaben",
            sanitized.positions.len(),
            sanitized.mandatory_details.len()
        )),
    )
    .await;

    let content = render_markdown(&request, supply, &sanitized, &entry_by_label, &web_results);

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
        created_assets: Vec::new(),
    }
}

fn render_markdown(
    request: &InvoiceItemsResearchRequest,
    supply: SupplyKind,
    sanitized: &Sanitized,
    entries: &HashMap<String, CitationEntry>,
    web_results: &[SearchResult],
) -> String {
    let mut content = String::new();
    content.push_str("# Rechnungspositionen und Pflichtangaben\n\n");
    content.push_str(&format!(
        "Rechnung für {} als {}, Kunde: {}, Steuerstatus: {}.\n\n",
        request.service.trim(),
        supply_kind_wording(supply),
        customer_wording(request.customer),
        tax_status_wording(request.tax_status),
    ));

    if !sanitized.positions.is_empty() {
        content.push_str("## Zulässige Positionen\n\n");
        content.push_str("| Position | Beschreibung | Steuerliche Behandlung | Beleg |\n");
        content.push_str("|---|---|---|---|\n");
        for position in &sanitized.positions {
            content.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                position.label,
                position.description,
                position.tax_treatment,
                beleg_cell(&position.refs, entries)
            ));
        }
        content.push('\n');
    }

    content.push_str("## Pflichtangaben\n\n");
    content.push_str("| Angabe | Erläuterung | Beleg |\n");
    content.push_str("|---|---|---|\n");
    for detail in &sanitized.mandatory_details {
        content.push_str(&format!(
            "| {} | {} | {} |\n",
            detail.label,
            detail.explanation,
            beleg_cell(&detail.refs, entries)
        ));
    }
    content.push('\n');

    if !sanitized.notes.is_empty() {
        content.push_str("## Hinweise\n\n");
        for note in &sanitized.notes {
            content.push_str(&format!(
                "- {} {}\n",
                note.text,
                beleg_cell(&note.refs, entries)
            ));
        }
        content.push('\n');
    }

    if sanitized.removed > 0 {
        content.push_str(&format!(
            "{} Angaben ohne Beleg wurden entfernt.\n\n",
            sanitized.removed
        ));
    }

    if !web_results.is_empty() {
        content.push_str("## Weiterführend\n\n");
        for result in web_results {
            content.push_str(&format!("- [{}]({})\n", result.title, result.url));
        }
        content.push('\n');
    }

    content.push_str("Hinweis: Dies ist keine Rechts- oder Steuerberatung.");
    content
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analysis_schema_is_strict_compliant() {
        crate::recipes::assert_strict_json_schema(&analysis_schema());
    }

    fn chunk(id: &str, section: &str, text: &str) -> ChunkRecord {
        ChunkRecord {
            id: id.to_string(),
            source_id: "src".to_string(),
            ordinal: 0,
            text: text.to_string(),
            page_from: None,
            page_to: None,
            section: Some(section.to_string()),
            token_count: 1,
        }
    }

    fn entry(label: &str, chunk_id: &str, source_kind: &str, section: &str) -> CitationEntry {
        CitationEntry {
            label: label.to_string(),
            chunk_id: chunk_id.to_string(),
            source_id: "src".to_string(),
            source_title: "UStG – Umsatzsteuergesetz".to_string(),
            source_kind: source_kind.to_string(),
            page_from: None,
            page_to: None,
            section: Some(section.to_string()),
            url: None,
        }
    }

    #[test]
    fn always_required_norms_are_present_for_every_case() {
        let needs = required_norms(
            SupplyKind::Service,
            Customer::InlandBusiness,
            TaxStatus::Kleinunternehmer,
        );
        let exact: Vec<String> = needs
            .iter()
            .filter_map(|n| match &n.need {
                Need::Exact(d) => Some(d.clone()),
                Need::Contains(..) => None,
            })
            .collect();
        for required in [
            "§ 14 Abs. 1",
            "§ 14 Abs. 2",
            "§ 14 Abs. 4",
            "§ 31 Abs. 1",
            "§ 33",
        ] {
            assert!(exact.contains(&required.to_string()), "missing {required}");
        }
    }

    #[test]
    fn kleinunternehmer_adds_its_own_norms() {
        let needs = required_norms(
            SupplyKind::Service,
            Customer::InlandPrivate,
            TaxStatus::Kleinunternehmer,
        );
        let designations: Vec<&str> = needs
            .iter()
            .filter_map(|n| match &n.need {
                Need::Exact(d) => Some(d.as_str()),
                Need::Contains(..) => None,
            })
            .collect();
        assert!(designations.contains(&"§ 19 Abs. 1"));
        assert!(designations.contains(&"§ 34a"));
        assert!(!designations.contains(&"§ 12 Abs. 1"));
    }

    #[test]
    fn regelbesteuerung_adds_its_own_norms_instead() {
        let needs = required_norms(
            SupplyKind::Service,
            Customer::InlandPrivate,
            TaxStatus::Regelbesteuerung,
        );
        let designations: Vec<&str> = needs
            .iter()
            .filter_map(|n| match &n.need {
                Need::Exact(d) => Some(d.as_str()),
                Need::Contains(..) => None,
            })
            .collect();
        assert!(designations.contains(&"§ 12 Abs. 1"));
        assert!(designations.contains(&"§ 12 Abs. 2"));
        assert!(designations.contains(&"§ 13a Abs. 1"));
        assert!(!designations.contains(&"§ 19 Abs. 1"));
    }

    #[test]
    fn eu_business_service_adds_the_reverse_charge_norms() {
        let needs = required_norms(
            SupplyKind::Service,
            Customer::EuBusiness,
            TaxStatus::Regelbesteuerung,
        );
        let designations: Vec<&str> = needs
            .iter()
            .filter_map(|n| match &n.need {
                Need::Exact(d) => Some(d.as_str()),
                Need::Contains(..) => None,
            })
            .collect();
        for required in [
            "§ 14a Abs. 1",
            "§ 18a Abs. 2",
            "§ 3a Abs. 2",
            "§ 13b Abs. 1",
            "§ 13b Abs. 5",
        ] {
            assert!(designations.contains(&required), "missing {required}");
        }
        assert!(!designations.contains(&"§ 6a Abs. 1"));
    }

    #[test]
    fn eu_business_goods_adds_the_intra_community_norms_and_a_text_match_need() {
        let needs = required_norms(
            SupplyKind::Goods,
            Customer::EuBusiness,
            TaxStatus::Regelbesteuerung,
        );
        assert!(needs.contains(&NormNeed::exact(USTG, "§ 6a Abs. 1")));
        assert!(needs.contains(&NormNeed::exact(USTG, "§ 18a Abs. 1")));
        assert!(needs.contains(&NormNeed::exact(USTG, "§ 14a Abs. 3")));
        assert!(needs.contains(&NormNeed::contains(
            USTG,
            "§ 4",
            "innergemeinschaftliche Lieferung"
        )));
    }

    #[test]
    fn eu_private_differs_by_supply_kind() {
        let service = required_norms(
            SupplyKind::Service,
            Customer::EuPrivate,
            TaxStatus::Regelbesteuerung,
        );
        assert!(service.contains(&NormNeed::exact(USTG, "§ 3a Abs. 1")));
        assert!(service.contains(&NormNeed::exact(USTG, "§ 3a Abs. 5")));

        let goods = required_norms(
            SupplyKind::Goods,
            Customer::EuPrivate,
            TaxStatus::Regelbesteuerung,
        );
        assert!(goods.contains(&NormNeed::exact(USTG, "§ 3c Abs. 1")));
    }

    #[test]
    fn third_country_differs_by_supply_kind() {
        let service = required_norms(
            SupplyKind::Service,
            Customer::ThirdCountry,
            TaxStatus::Regelbesteuerung,
        );
        assert!(service.contains(&NormNeed::exact(USTG, "§ 3a Abs. 2")));
        assert!(service.contains(&NormNeed::exact(USTG, "§ 3a Abs. 3")));

        let goods = required_norms(
            SupplyKind::Goods,
            Customer::ThirdCountry,
            TaxStatus::Regelbesteuerung,
        );
        assert!(goods.contains(&NormNeed::exact(USTG, "§ 6 Abs. 1")));
        assert!(goods.contains(&NormNeed::contains(USTG, "§ 4", "Ausfuhrlieferung")));
    }

    #[test]
    fn inland_customers_add_nothing_extra() {
        let business = required_norms(
            SupplyKind::Service,
            Customer::InlandBusiness,
            TaxStatus::Regelbesteuerung,
        );
        let private = required_norms(
            SupplyKind::Service,
            Customer::InlandPrivate,
            TaxStatus::Regelbesteuerung,
        );
        assert_eq!(business.len(), private.len());
    }

    #[test]
    fn find_chunk_matches_an_exact_designation() {
        let chunks = vec![
            chunk("c1", "§ 14 Abs. 1", "Text 1"),
            chunk("c2", "§ 14 Abs. 2", "Text 2"),
        ];
        let found = find_chunk(&chunks, &Need::Exact("§ 14 Abs. 2".to_string())).unwrap();
        assert_eq!(found.id, "c2");
    }

    #[test]
    fn find_chunk_returns_none_for_a_missing_designation() {
        let chunks = vec![chunk("c1", "§ 14 Abs. 1", "Text 1")];
        assert!(find_chunk(&chunks, &Need::Exact("§ 99".to_string())).is_none());
    }

    #[test]
    fn find_chunk_matches_a_text_containing_need_within_the_prefix() {
        let chunks = vec![
            chunk("c1", "§ 4 Nr. 1", "Ausfuhrlieferungen sind steuerfrei."),
            chunk(
                "c2",
                "§ 4 Nr. 2",
                "Innergemeinschaftliche Lieferungen sind steuerfrei.",
            ),
        ];
        let found = find_chunk(&chunks, &Need::Contains("§ 4", "Ausfuhrlieferung")).unwrap();
        assert_eq!(found.id, "c1");
    }

    #[test]
    fn single_unnumbered_absatz_matches_its_bare_designation() {
        let chunks = vec![chunk("c1", "§ 33", "Text ohne Absatznummer.")];
        let found = find_chunk(&chunks, &Need::Exact("§ 33".to_string())).unwrap();
        assert_eq!(found.id, "c1");
    }

    #[test]
    fn labels_are_found_in_the_forms_models_actually_write() {
        assert_eq!(labels_in("S3"), vec!["S3"]);
        assert_eq!(labels_in("[S3]"), vec!["S3"]);
        assert_eq!(labels_in("S3 (UStG § 14 Abs. 4)"), vec!["S3"]);
        assert_eq!(labels_in("s1, S12"), vec!["S1", "S12"]);
        assert!(labels_in("UStG § 14 Abs. 4").is_empty());
        assert!(labels_in("USS3 S4a").is_empty());
    }

    #[test]
    fn sanitize_drops_unknown_refs_but_keeps_the_entry_with_a_remaining_valid_one() {
        let known: HashSet<String> = ["S1".to_string()].into_iter().collect();
        let decision = AnalysisDecision {
            positions: vec![PositionDraft {
                label: "Beratung".into(),
                description: "Beschreibung".into(),
                tax_treatment: "steuerpflichtig".into(),
                refs: vec!["S1".into(), "S99".into()],
            }],
            mandatory_details: vec![],
            notes: vec![],
        };
        let sanitized = sanitize_analysis(decision, &known);
        assert_eq!(sanitized.positions.len(), 1);
        assert_eq!(sanitized.positions[0].refs, vec!["S1".to_string()]);
        assert_eq!(sanitized.removed, 0);
    }

    #[test]
    fn sanitize_removes_entries_left_without_any_valid_ref_and_counts_them() {
        let known: HashSet<String> = ["S1".to_string()].into_iter().collect();
        let decision = AnalysisDecision {
            positions: vec![PositionDraft {
                label: "Beratung".into(),
                description: "Beschreibung".into(),
                tax_treatment: "steuerpflichtig".into(),
                refs: vec!["S99".into()],
            }],
            mandatory_details: vec![MandatoryDraft {
                label: "Angabe".into(),
                explanation: "Erläuterung".into(),
                refs: vec![],
            }],
            notes: vec![NoteDraft {
                text: "Hinweis".into(),
                refs: vec!["S42".into()],
            }],
        };
        let sanitized = sanitize_analysis(decision, &known);
        assert!(sanitized.positions.is_empty());
        assert!(sanitized.mandatory_details.is_empty());
        assert!(sanitized.notes.is_empty());
        assert_eq!(sanitized.removed, 3);
    }

    #[test]
    fn sanitize_caps_field_lengths_and_entry_counts() {
        let known: HashSet<String> = ["S1".to_string()].into_iter().collect();
        let long = "x".repeat(1000);
        let decision = AnalysisDecision {
            positions: (0..20)
                .map(|_| PositionDraft {
                    label: long.clone(),
                    description: long.clone(),
                    tax_treatment: long.clone(),
                    refs: vec!["S1".into()],
                })
                .collect(),
            mandatory_details: (0..30)
                .map(|_| MandatoryDraft {
                    label: "Angabe".into(),
                    explanation: long.clone(),
                    refs: vec!["S1".into()],
                })
                .collect(),
            notes: (0..15)
                .map(|_| NoteDraft {
                    text: long.clone(),
                    refs: vec!["S1".into()],
                })
                .collect(),
        };
        let sanitized = sanitize_analysis(decision, &known);
        assert_eq!(sanitized.positions.len(), MAX_POSITIONS);
        assert_eq!(sanitized.mandatory_details.len(), MAX_MANDATORY_DETAILS);
        assert_eq!(sanitized.notes.len(), MAX_NOTES);
        assert_eq!(
            sanitized.positions[0].label.chars().count(),
            MAX_LABEL_CHARS
        );
        assert_eq!(
            sanitized.positions[0].description.chars().count(),
            MAX_MEDIUM_CHARS
        );
        assert_eq!(sanitized.notes[0].text.chars().count(), MAX_TEXT_CHARS);
    }

    #[test]
    fn beleg_cell_renders_the_marker_and_the_designation_from_the_citation_entry() {
        let mut entries = HashMap::new();
        entries.insert("S1".to_string(), entry("S1", "c1", "law", "§ 14 Abs. 4"));
        let cell = beleg_cell(&["S1".to_string()], &entries);
        assert_eq!(cell, "[S1] UStG § 14 Abs. 4");
    }

    #[test]
    fn beleg_cell_lists_every_ref_marker_and_deduplicates_designations() {
        let mut entries = HashMap::new();
        entries.insert("S1".to_string(), entry("S1", "c1", "law", "§ 14 Abs. 4"));
        entries.insert("S2".to_string(), entry("S2", "c2", "law", "§ 19 Abs. 1"));
        let cell = beleg_cell(&["S1".to_string(), "S2".to_string()], &entries);
        assert_eq!(cell, "[S1][S2] UStG § 14 Abs. 4, UStG § 19 Abs. 1");
    }

    #[test]
    fn render_markdown_contains_both_tables_and_ends_with_the_required_line() {
        let request = InvoiceItemsResearchRequest {
            service: "Beratungsleistung".into(),
            supply_kind: Some(SupplyKind::Service),
            customer: Customer::InlandBusiness,
            tax_status: TaxStatus::Kleinunternehmer,
            notes: None,
        };
        let mut entries = HashMap::new();
        entries.insert("S1".to_string(), entry("S1", "c1", "law", "§ 19 Abs. 1"));
        let sanitized = Sanitized {
            positions: vec![PositionDraft {
                label: "Beratung".into(),
                description: "Beschreibung".into(),
                tax_treatment: "steuerfrei nach § 19".into(),
                refs: vec!["S1".into()],
            }],
            mandatory_details: vec![MandatoryDraft {
                label: "Hinweis auf Kleinunternehmerregelung".into(),
                explanation: "Pflichtangabe nach § 19".into(),
                refs: vec!["S1".into()],
            }],
            notes: vec![],
            removed: 0,
        };
        let markdown = render_markdown(&request, SupplyKind::Service, &sanitized, &entries, &[]);
        assert!(markdown.contains("## Zulässige Positionen"));
        assert!(markdown.contains("## Pflichtangaben"));
        assert!(markdown.contains("[S1] UStG § 19 Abs. 1"));
        assert!(markdown.ends_with("Hinweis: Dies ist keine Rechts- oder Steuerberatung."));
    }

    #[test]
    fn render_markdown_reports_removed_entries_and_further_reading() {
        let request = InvoiceItemsResearchRequest {
            service: "Beratungsleistung".into(),
            supply_kind: Some(SupplyKind::Service),
            customer: Customer::InlandBusiness,
            tax_status: TaxStatus::Kleinunternehmer,
            notes: None,
        };
        let entries = HashMap::new();
        let sanitized = Sanitized {
            positions: vec![],
            mandatory_details: vec![],
            notes: vec![],
            removed: 2,
        };
        let web = vec![SearchResult {
            title: "Pflichtangaben einer Rechnung".into(),
            url: "https://example.com/pflichtangaben".into(),
            snippet: "…".into(),
            engine: None,
            published: None,
        }];
        let markdown = render_markdown(&request, SupplyKind::Service, &sanitized, &entries, &web);
        assert!(markdown.contains("2 Angaben ohne Beleg wurden entfernt."));
        assert!(markdown.contains("## Weiterführend"));
        assert!(markdown.contains("https://example.com/pflichtangaben"));
    }
}
