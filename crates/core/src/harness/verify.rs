//! Checks a finished answer against the chunks it cites: splits the text
//! into sentence-sized units, decides which ones even need a citation,
//! and asks a model (falling back to a reranker) whether the cited
//! excerpts actually back up each claim.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::harness::citations::{extract_labels, CitationEntry};
use crate::harness::json_repair::salvage_array_objects;
use crate::harness::modes::Mode;
use crate::llm::{ChatMessage, ChatRequest, LlmProvider, Role};
use crate::retrieval::embed::Reranker;

/// One sentence-sized unit of an answer, with byte offsets into the
/// original text (`&text[start..end] == span.text` always holds).
#[derive(Debug, Clone, PartialEq)]
pub struct SentenceSpan {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Supported,
    Weak,
    Unsupported,
    Uncited,
    Unchecked,
    NotAClaim,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SentenceCheck {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub labels: Vec<String>,
    pub verdict: Verdict,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Counts {
    pub supported: usize,
    pub weak: usize,
    pub unsupported: usize,
    pub uncited: usize,
    pub unchecked: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationReport {
    pub sentences: Vec<SentenceCheck>,
    pub method: String,
    pub counts: Counts,
}

// --- sentence splitting -----------------------------------------------

const ABBREVIATIONS: &[&str] = &[
    "z", "B", "u", "a", "d", "h", "Abs", "Nr", "S", "vgl", "bzw", "ca", "Dr", "Prof", "Art", "ggf",
    "i", "V", "m",
];

fn closing_mark(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\'' | '“' | '”' | '„' | '‚' | '’' | '‘' | ')' | '»' | '«'
    )
}

/// Collects the run of alphabetic characters immediately before `idx`
/// (exclusive) in `chars`, stopping at the first non-alphabetic one.
fn token_before(chars: &[(usize, char)], idx: usize) -> String {
    let mut start = idx;
    while start > 0 && chars[start - 1].1.is_alphabetic() {
        start -= 1;
    }
    chars[start..idx].iter().map(|(_, c)| *c).collect()
}

fn should_suppress_period(chars: &[(usize, char)], idx: usize) -> bool {
    if idx == 0 {
        return false;
    }
    let prev = chars[idx - 1].1;
    if prev.is_ascii_digit() {
        // A digit directly followed by another digit is a decimal point
        // or thousands separator (`1.000`): never a sentence end. A
        // short digit run (1-2 digits) in front of the dot is usually an
        // ordinal or a day-of-month (`1. Januar`, `am 3. März`): keep it
        // whole too. A longer run — a year ending the sentence — is a
        // real terminator.
        if chars.get(idx + 1).map(|(_, c)| c.is_ascii_digit()) == Some(true) {
            return true;
        }
        let mut start = idx;
        while start > 0 && chars[start - 1].1.is_ascii_digit() {
            start -= 1;
        }
        return idx - start <= 2;
    }
    let token = token_before(chars, idx);
    if token.is_empty() {
        return false;
    }
    if token == "usw" {
        let mut probe = idx + 1;
        while probe < chars.len() && chars[probe].1 == ' ' {
            probe += 1;
        }
        return probe < chars.len() && chars[probe].1.is_lowercase();
    }
    ABBREVIATIONS.contains(&token.as_str())
}

/// Looks for a citation-label group (`[S1]`, `[S1, S2]`, ...) starting at
/// `open_idx` (which must point at `[`). Returns the index of the
/// matching `]` when found.
fn label_group_close(chars: &[(usize, char)], open_idx: usize) -> Option<usize> {
    if chars.get(open_idx + 1).map(|(_, c)| *c) != Some('S') {
        return None;
    }
    let mut i = open_idx + 1;
    while i < chars.len() {
        if chars[i].1 == ']' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Splits one contiguous run of prose (no markdown structure) into
/// sentence byte-ranges relative to the start of `s`.
fn split_prose(s: &str) -> Vec<(usize, usize)> {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let byte_len = s.len();
    let mut spans = Vec::new();
    let mut sent_start = 0usize;
    let mut idx = 0usize;
    while idx < chars.len() {
        let ch = chars[idx].1;
        let is_terminator = matches!(ch, '.' | '!' | '?');
        if is_terminator && !(ch == '.' && should_suppress_period(&chars, idx)) {
            let mut end_idx = idx + 1;
            while end_idx < chars.len() && closing_mark(chars[end_idx].1) {
                end_idx += 1;
            }
            loop {
                let mut probe = end_idx;
                while probe < chars.len() && chars[probe].1 == ' ' {
                    probe += 1;
                }
                if probe < chars.len() && chars[probe].1 == '[' {
                    if let Some(close) = label_group_close(&chars, probe) {
                        end_idx = close + 1;
                        continue;
                    }
                }
                break;
            }
            let end_byte = chars.get(end_idx).map(|(b, _)| *b).unwrap_or(byte_len);
            let start_byte = chars[sent_start].0;
            spans.push((start_byte, end_byte));
            let mut next_idx = end_idx;
            while next_idx < chars.len() && chars[next_idx].1.is_whitespace() {
                next_idx += 1;
            }
            sent_start = next_idx;
            idx = next_idx;
            continue;
        }
        idx += 1;
    }
    if sent_start < chars.len() {
        spans.push((chars[sent_start].0, byte_len));
    }
    spans
}

fn is_list_item(trimmed: &str) -> bool {
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        return true;
    }
    let digits_end = trimmed.find(|c: char| !c.is_ascii_digit()).unwrap_or(0);
    digits_end > 0 && trimmed[digits_end..].starts_with(". ")
}

/// Splits an answer into sentence-sized units. Headings, list items and
/// table rows are each their own unit; fenced code blocks are skipped;
/// ordinary prose is split on `.`/`!`/`?`, with German abbreviations,
/// ordinals/dates, decimals and legal references kept whole, and any
/// citation labels trailing the terminator kept with the sentence.
pub fn split_sentences(text: &str) -> Vec<SentenceSpan> {
    let mut spans = Vec::new();
    let mut in_code_fence = false;
    let mut paragraph_start: Option<usize> = None;
    let mut paragraph_end = 0usize;

    let flush_paragraph = |start: Option<usize>, end: usize, out: &mut Vec<SentenceSpan>| {
        if let Some(start) = start {
            if end > start {
                let sub = &text[start..end];
                for (local_start, local_end) in split_prose(sub) {
                    let abs_start = start + local_start;
                    let abs_end = start + local_end;
                    let piece = text[abs_start..abs_end].trim_end();
                    if piece.is_empty() {
                        continue;
                    }
                    let trimmed_end = abs_start + piece.len();
                    out.push(SentenceSpan {
                        start: abs_start,
                        end: trimmed_end,
                        text: text[abs_start..trimmed_end].to_string(),
                    });
                }
            }
        }
    };

    let mut offset = 0usize;
    for raw_line in text.split_inclusive('\n') {
        let line_no_nl = raw_line.strip_suffix('\n').unwrap_or(raw_line);
        let line_start = offset;
        offset += raw_line.len();

        let leading_ws = line_no_nl.len() - line_no_nl.trim_start().len();
        let trimmed = line_no_nl.trim();
        let content_start = line_start + leading_ws;

        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            flush_paragraph(paragraph_start, paragraph_end, &mut spans);
            paragraph_start = None;
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence {
            continue;
        }
        if trimmed.is_empty() {
            flush_paragraph(paragraph_start, paragraph_end, &mut spans);
            paragraph_start = None;
            continue;
        }
        if trimmed.starts_with('#') || is_list_item(trimmed) || trimmed.starts_with('|') {
            flush_paragraph(paragraph_start, paragraph_end, &mut spans);
            paragraph_start = None;
            let end = content_start + trimmed.len();
            spans.push(SentenceSpan {
                start: content_start,
                end,
                text: text[content_start..end].to_string(),
            });
            continue;
        }

        if paragraph_start.is_none() {
            paragraph_start = Some(content_start);
        }
        paragraph_end = content_start + trimmed.len();
    }
    flush_paragraph(paragraph_start, paragraph_end, &mut spans);
    spans
}

/// Strips citation-label groups (`[S1]`, `[S1][S2]`, ...) out of a
/// sentence, for feeding to the reranker as a plain query.
fn strip_labels(text: &str) -> String {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].1 == '[' {
            if let Some(close) = label_group_close(&chars, i) {
                i = close + 1;
                continue;
            }
        }
        out.push(chars[i].1);
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

const PAGE_NOTE_PREFIX: &str = "(S. ";

/// Matches a `(S. <digits>)` page note (the form the `write` step's own
/// citation style appends after a label) at the very start of `chars`,
/// returning how many characters it spans.
fn match_page_note(chars: &[char]) -> Option<usize> {
    let prefix: Vec<char> = PAGE_NOTE_PREFIX.chars().collect();
    if chars.len() < prefix.len() || chars[..prefix.len()] != prefix[..] {
        return None;
    }
    let mut i = prefix.len();
    let digits_start = i;
    while i < chars.len() && chars[i].is_ascii_digit() {
        i += 1;
    }
    if i == digits_start {
        return None;
    }
    if chars.get(i) == Some(&')') {
        Some(i + 1)
    } else {
        None
    }
}

/// Strips every `(S. <digits>)` page note out of `text`.
fn strip_page_notes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < chars.len() {
        if let Some(consumed) = match_page_note(&chars[i..]) {
            i += consumed;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// The literal marker [`check_quotes_in_sentence`] in the
/// `literature_review` recipe appends after an unverified quote.
const SINNGEMAESS_MARKER: &str = "[sinngemäß]";

/// A sentence span is "marker-only" when, after removing `[S<n>]`
/// citation labels, the literal [`SINNGEMAESS_MARKER`], `(S. <n>)` page
/// notes and all punctuation, nothing with a letter or digit is left -
/// i.e. it carries no claim of its own, just leftover markup from an
/// earlier step (typically a trailing fragment next to a quote that lost
/// its quotation marks). Such a span gets [`Verdict::NotAClaim`] instead
/// of being checked as its own (empty) claim; its labels, if any, belong
/// to whatever real claim sentence precedes it.
fn is_marker_only_fragment(text: &str) -> bool {
    let without_labels = strip_labels(text);
    let without_marker = without_labels.replace(SINNGEMAESS_MARKER, "");
    let without_page_notes = strip_page_notes(&without_marker);
    !without_page_notes.chars().any(|c| c.is_alphanumeric())
}

// --- classification ------------------------------------------------

const META_PREFIXES: &[&str] = &[
    "Zusammenfassend",
    "Hier ist",
    "Hier sind",
    "Gerne",
    "Im Folgenden",
    "Kurz gesagt",
];

const LEGAL_FOOTER: &str = "Hinweis: Dies ist keine Rechtsberatung.";

/// Decides the verdict for a sentence that carries no citation label, or
/// returns `Uncited` for one that needs a closer look (handled by the
/// caller; this function never looks at the cited excerpts).
pub fn classify_uncited(sentence: &str, mode: Mode, registry_is_empty: bool) -> Verdict {
    if mode == Mode::General && registry_is_empty {
        return Verdict::NotAClaim;
    }
    let trimmed = sentence.trim();
    if trimmed.chars().count() < 40 {
        return Verdict::NotAClaim;
    }
    if trimmed.ends_with('?') {
        return Verdict::NotAClaim;
    }
    if trimmed.starts_with('#') {
        return Verdict::NotAClaim;
    }
    if trimmed == LEGAL_FOOTER {
        return Verdict::NotAClaim;
    }
    if META_PREFIXES.iter().any(|p| trimmed.starts_with(p)) {
        return Verdict::NotAClaim;
    }
    let mentions_sources = trimmed.contains("Ausschnitte") || trimmed.contains("Quellen");
    let negated = trimmed.contains("nicht") || trimmed.contains("keine");
    if mentions_sources && negated {
        return Verdict::NotAClaim;
    }
    Verdict::Uncited
}

/// True if `answer` has at least one sentence that would end up with a
/// verdict other than [`Verdict::NotAClaim`] — i.e. there is something
/// for [`verify_answer`] to actually check. Cheap: no model or reranker
/// calls, just the same splitting/classification `verify_answer` does.
pub fn has_checkable_claims(answer: &str, mode: Mode, registry_is_empty: bool) -> bool {
    split_sentences(answer).iter().any(|span| {
        if is_marker_only_fragment(&span.text) {
            return false;
        }
        let labels = extract_labels(&span.text);
        if !labels.is_empty() {
            return true;
        }
        classify_uncited(&span.text, mode, registry_is_empty) != Verdict::NotAClaim
    })
}

// --- model / reranker checking --------------------------------------

/// The model used to check cited claims against their excerpts.
pub struct ModelChecker {
    pub provider: Arc<dyn LlmProvider>,
    pub model: String,
    pub json_schema: bool,
}

pub struct VerifyInput<'a> {
    pub answer: &'a str,
    pub mode: Mode,
    pub entries: &'a [CitationEntry],
    pub chunk_texts: &'a HashMap<String, String>,
    pub checker: Option<ModelChecker>,
    pub reranker: Option<Arc<dyn Reranker>>,
}

const SYSTEM_PROMPT: &str = "Du prüfst, ob Textausschnitte Aussagen belegen. Bewerte ausschließlich anhand der Ausschnitte, nicht anhand deines Wissens.";

const EXCERPT_CAP: usize = 1200;
const MAX_PROMPT_CHARS: usize = 6000 * 4;
/// Upper bound on how many claims go into a single model-check request,
/// on top of the character budget above. A reasoning model spends tokens
/// thinking before it writes any JSON, so a request with too many claims
/// risks running out of output tokens before the reply is complete.
const MAX_CLAIMS_PER_BATCH: usize = 8;
/// `max_tokens` for a model-check request: generous enough to leave room
/// for a reasoning model's hidden thinking tokens as well as the JSON
/// reply itself.
const MAX_TOKENS_PER_CLAIM: u32 = 200;
const MAX_TOKENS_BASE: u32 = 2000;

fn capped(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let truncated: String = text.chars().take(max_chars).collect();
        format!("{truncated}…")
    }
}

struct Claim {
    check_idx: usize,
    text: String,
    evidence: Vec<(String, String)>,
}

fn build_user_prompt(claims: &[&Claim]) -> String {
    let mut out = String::new();
    for (n, claim) in claims.iter().enumerate() {
        let n = n + 1;
        out.push_str(&format!("{n}. Aussage: \"{}\"\n", claim.text));
        out.push_str("Ausschnitte:\n");
        for (label, text) in &claim.evidence {
            out.push_str(&format!("[{label}] {}\n", capped(text, EXCERPT_CAP)));
        }
        out.push('\n');
    }
    out.push_str(
        "Bewertungsmaßstab:\n\
         - supported: Der Ausschnitt sagt das ausdrücklich oder in klarer Umschreibung.\n\
         - weak: Der Ausschnitt stützt die Aussage nur teilweise oder ist nur thematisch verwandt.\n\
         - unsupported: Die Aussage steht nicht im Ausschnitt oder widerspricht ihm.\n\n\
         Antworte ausschließlich mit JSON in dieser Form:\n\
         {\"results\":[{\"n\":1,\"verdict\":\"supported\",\"reason\":\"kurz\"}]}",
    );
    out
}

fn response_json_schema() -> Value {
    json!({
        "type": "json_schema",
        "json_schema": {
            "name": "verification_results",
            "schema": {
                "type": "object",
                "properties": {
                    "results": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "n": { "type": "integer" },
                                "verdict": {
                                    "type": "string",
                                    "enum": ["supported", "weak", "unsupported"]
                                },
                                "reason": { "type": "string" }
                            },
                            "required": ["n", "verdict"]
                        }
                    }
                },
                "required": ["results"]
            }
        }
    })
}

struct ParsedResult {
    n: i64,
    verdict: Verdict,
    reason: Option<String>,
}

fn verdict_from_str(s: &str) -> Option<Verdict> {
    match s.to_lowercase().as_str() {
        "supported" | "gestützt" => Some(Verdict::Supported),
        "weak" | "schwach" => Some(Verdict::Weak),
        "unsupported" | "ungedeckt" => Some(Verdict::Unsupported),
        _ => None,
    }
}

fn parse_result_object(item: &Value) -> Option<ParsedResult> {
    let n = item.get("n")?.as_i64()?;
    let verdict_str = item.get("verdict")?.as_str()?;
    let verdict = verdict_from_str(verdict_str)?;
    let reason = item
        .get("reason")
        .and_then(|v| v.as_str())
        .map(|s| s.chars().take(200).collect::<String>());
    Some(ParsedResult { n, verdict, reason })
}

/// Tolerantly parses a model reply into a list of `(n, verdict, reason)`.
/// Accepts a fenced or bare JSON object with a `results` array, or a bare
/// JSON array of result objects directly. When the reply is truncated
/// (the model ran out of output tokens mid-stream), falls back to
/// salvaging whatever complete result objects can still be found before
/// the cut, instead of dropping the whole batch.
fn parse_reply(reply: &str) -> Vec<ParsedResult> {
    let trimmed = reply.trim();
    let candidate = if let Some(start) = trimmed.find("```") {
        let after = &trimmed[start + 3..];
        let after = after.strip_prefix("json").unwrap_or(after);
        match after.find("```") {
            Some(end) => after[..end].trim(),
            None => after.trim(),
        }
    } else {
        trimmed
    };

    let obj_start = candidate.find(['{', '[']);
    let Some(obj_start) = obj_start else {
        return Vec::new();
    };
    let candidate = &candidate[obj_start..];

    let value: Value = match serde_json::from_str(candidate) {
        Ok(v) => v,
        Err(_) => {
            return salvage_array_objects(candidate)
                .iter()
                .filter_map(parse_result_object)
                .collect();
        }
    };

    let results = if let Some(arr) = value.as_array() {
        arr.clone()
    } else if let Some(arr) = value.get("results").and_then(|v| v.as_array()) {
        arr.clone()
    } else {
        return Vec::new();
    };

    results.iter().filter_map(parse_result_object).collect()
}

/// Groups claims into batches that each stay under the prompt budget.
fn batch_claims(claims: &[Claim]) -> Vec<Vec<&Claim>> {
    let mut batches: Vec<Vec<&Claim>> = Vec::new();
    let mut current: Vec<&Claim> = Vec::new();
    let mut current_chars = 0usize;
    for claim in claims {
        let mut claim_chars = claim.text.len();
        for (label, text) in &claim.evidence {
            claim_chars += label.len() + capped(text, EXCERPT_CAP).len();
        }
        let exceeds_budget = !current.is_empty() && current_chars + claim_chars > MAX_PROMPT_CHARS;
        let exceeds_count = current.len() >= MAX_CLAIMS_PER_BATCH;
        if exceeds_budget || exceeds_count {
            batches.push(std::mem::take(&mut current));
            current_chars = 0;
        }
        current.push(claim);
        current_chars += claim_chars;
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

/// Sends one batch to the model, retrying once on an empty/unparseable
/// reply or a transport error. Returns the parsed results, or an error
/// describing the last failure once both attempts came up empty.
async fn attempt_batch(
    checker: &ModelChecker,
    batch: &[&Claim],
) -> Result<Vec<ParsedResult>, String> {
    let prompt = build_user_prompt(batch);
    let max_tokens = (batch.len() as u32) * MAX_TOKENS_PER_CLAIM + MAX_TOKENS_BASE;
    let request = ChatRequest {
        model: checker.model.clone(),
        messages: vec![
            ChatMessage::new(Role::System, SYSTEM_PROMPT),
            ChatMessage::new(Role::User, prompt),
        ],
        tools: None,
        response_format: if checker.json_schema {
            Some(response_json_schema())
        } else {
            None
        },
        temperature: Some(0.0),
        max_tokens: Some(max_tokens),
    };

    let mut last_error: Option<String> = None;
    for _attempt in 0..2 {
        match checker.provider.chat(request.clone()).await {
            Ok(response) => {
                let parsed = parse_reply(&response.content);
                if !parsed.is_empty() {
                    return Ok(parsed);
                }
                last_error = Some("unparseable reply".to_string());
            }
            Err(err) => {
                last_error = Some(err.to_string());
            }
        }
    }
    Err(last_error.unwrap_or_else(|| "unparseable reply".to_string()))
}

/// Maps each parsed result back to its claim via the 1-based position it
/// was given in the prompt, and records the verdict for that claim.
fn insert_parsed(
    batch: &[&Claim],
    parsed: Vec<ParsedResult>,
    settled: &mut HashMap<usize, (Verdict, Option<String>)>,
) {
    for result in parsed {
        if result.n < 1 {
            continue;
        }
        let local_idx = (result.n - 1) as usize;
        if let Some(claim) = batch.get(local_idx) {
            settled.insert(claim.check_idx, (result.verdict, result.reason));
        }
    }
}

/// Settles one batch of claims against the model, splitting it in half
/// and trying each half once more if the whole batch came back empty.
/// Claims whose half also fails stay unsettled (and so end up
/// `Unchecked`, or get a last chance from the reranker); this never
/// panics on a provider error.
async fn settle_batch(
    checker: &ModelChecker,
    batch: &[&Claim],
    settled: &mut HashMap<usize, (Verdict, Option<String>)>,
) {
    match attempt_batch(checker, batch).await {
        Ok(parsed) => insert_parsed(batch, parsed, settled),
        Err(err) => {
            if batch.len() > 1 {
                let mid = batch.len() / 2;
                let (left, right) = batch.split_at(mid);
                for half in [left, right] {
                    match attempt_batch(checker, half).await {
                        Ok(parsed) => insert_parsed(half, parsed, settled),
                        Err(half_err) => {
                            tracing::warn!(
                                batch_size = half.len(),
                                error = %half_err,
                                "model check batch failed, claims left unchecked"
                            );
                        }
                    }
                }
            } else {
                tracing::warn!(
                    batch_size = batch.len(),
                    error = %err,
                    "model check batch failed, claim left unchecked"
                );
            }
        }
    }
}

/// Runs the model check for every claim, returning `true` if at least
/// one claim was settled this way.
async fn run_model_checks(
    checker: &ModelChecker,
    claims: &[Claim],
) -> HashMap<usize, (Verdict, Option<String>)> {
    let mut settled: HashMap<usize, (Verdict, Option<String>)> = HashMap::new();
    for batch in batch_claims(claims) {
        settle_batch(checker, &batch, &mut settled).await;
    }
    settled
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

async fn run_reranker_checks(reranker: &dyn Reranker, claims: &[Claim]) -> HashMap<usize, Verdict> {
    let mut settled = HashMap::new();
    for claim in claims {
        let query = strip_labels(&claim.text);
        let docs: Vec<String> = claim.evidence.iter().map(|(_, t)| t.clone()).collect();
        let Ok(scores) = reranker.rerank(&query, docs).await else {
            continue;
        };
        let Some(best) = scores
            .into_iter()
            .map(sigmoid)
            .fold(None, |acc: Option<f32>, s| {
                Some(acc.map_or(s, |a| a.max(s)))
            })
        else {
            continue;
        };
        let verdict = if best >= 0.6 {
            Verdict::Supported
        } else if best >= 0.2 {
            Verdict::Weak
        } else {
            Verdict::Unsupported
        };
        settled.insert(claim.check_idx, verdict);
    }
    settled
}

/// Verifies every citation-bearing and uncited claim in `input.answer`
/// against the excerpts it names, preferring a model check, falling back
/// to a reranker, and leaving anything neither can settle as
/// `Unchecked`.
pub async fn verify_answer(input: VerifyInput<'_>) -> VerificationReport {
    let spans = split_sentences(input.answer);
    let registry_empty = input.entries.is_empty();
    let entries_by_label: HashMap<&str, &CitationEntry> = input
        .entries
        .iter()
        .map(|e| (e.label.as_str(), e))
        .collect();

    let mut checks: Vec<SentenceCheck> = Vec::with_capacity(spans.len());
    // Index of the most recent check that is an actual claim (cited or
    // not) rather than `NotAClaim` - where a marker-only fragment's own
    // labels, if it has any, get merged into.
    let mut last_claim_idx: Option<usize> = None;
    for span in &spans {
        let labels = extract_labels(&span.text);
        let marker_only = is_marker_only_fragment(&span.text);
        let verdict = if marker_only {
            Verdict::NotAClaim
        } else if labels.is_empty() {
            classify_uncited(&span.text, input.mode, registry_empty)
        } else {
            Verdict::Unchecked
        };
        if marker_only && !labels.is_empty() {
            if let Some(prev_idx) = last_claim_idx {
                checks[prev_idx].labels.extend(labels.clone());
            }
        }
        let idx = checks.len();
        checks.push(SentenceCheck {
            start: span.start,
            end: span.end,
            text: span.text.clone(),
            labels,
            verdict,
            note: None,
        });
        if verdict != Verdict::NotAClaim {
            last_claim_idx = Some(idx);
        }
    }

    let mut claims: Vec<Claim> = Vec::new();
    for (idx, check) in checks.iter_mut().enumerate() {
        if check.labels.is_empty() || check.verdict == Verdict::NotAClaim {
            continue;
        }
        let mut evidence = Vec::new();
        for label in &check.labels {
            let Some(entry) = entries_by_label.get(label.as_str()) else {
                continue;
            };
            if let Some(text) = input.chunk_texts.get(&entry.chunk_id) {
                evidence.push((label.clone(), text.clone()));
            }
        }
        if evidence.is_empty() {
            check.note = Some("Beleg nicht gefunden.".to_string());
            continue;
        }
        claims.push(Claim {
            check_idx: idx,
            text: check.text.clone(),
            evidence,
        });
    }

    let mut used_model = false;
    let mut used_reranker = false;

    if !claims.is_empty() {
        if let Some(checker) = &input.checker {
            let settled = run_model_checks(checker, &claims).await;
            if !settled.is_empty() {
                used_model = true;
            }
            for (idx, (verdict, reason)) in settled {
                checks[idx].verdict = verdict;
                checks[idx].note = reason;
            }
        }

        let remaining: Vec<&Claim> = claims
            .iter()
            .filter(|c| checks[c.check_idx].verdict == Verdict::Unchecked)
            .collect();
        if !remaining.is_empty() {
            if let Some(reranker) = &input.reranker {
                if reranker.is_ready() {
                    let remaining_owned: Vec<Claim> = remaining
                        .iter()
                        .map(|c| Claim {
                            check_idx: c.check_idx,
                            text: c.text.clone(),
                            evidence: c.evidence.clone(),
                        })
                        .collect();
                    let settled = run_reranker_checks(reranker.as_ref(), &remaining_owned).await;
                    if !settled.is_empty() {
                        used_reranker = true;
                    }
                    for (idx, verdict) in settled {
                        checks[idx].verdict = verdict;
                    }
                }
            }
        }
    }

    let method = if used_model {
        "model"
    } else if used_reranker {
        "reranker"
    } else {
        "none"
    };

    let mut counts = Counts::default();
    for check in &checks {
        match check.verdict {
            Verdict::Supported => counts.supported += 1,
            Verdict::Weak => counts.weak += 1,
            Verdict::Unsupported => counts.unsupported += 1,
            Verdict::Uncited => counts.uncited += 1,
            Verdict::Unchecked => counts.unchecked += 1,
            Verdict::NotAClaim => {}
        }
    }

    VerificationReport {
        sentences: checks,
        method: method.to_string(),
        counts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::mock::MockProvider;
    use crate::llm::{ChatResponse, LlmError};
    use async_trait::async_trait;

    fn assert_spans_match(text: &str, spans: &[SentenceSpan]) {
        for span in spans {
            assert_eq!(&text[span.start..span.end], span.text);
        }
    }

    #[test]
    fn splits_plain_sentences_on_terminators() {
        let text = "Der Vermieter muss kündigen. Das ist klar.";
        let spans = split_sentences(text);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].text, "Der Vermieter muss kündigen.");
        assert_eq!(spans[1].text, "Das ist klar.");
        assert_spans_match(text, &spans);
    }

    #[test]
    fn keeps_abbreviations_from_splitting() {
        let text = "Das gilt z. B. für Mietverträge. Auch u. a. für WGs steht das so da.";
        let spans = split_sentences(text);
        assert_eq!(spans.len(), 2);
        assert_spans_match(text, &spans);
    }

    #[test]
    fn keeps_usw_mid_sentence_but_splits_at_a_real_end() {
        let text = "Möbel, Geschirr usw. gehören dazu. Neuer Satz beginnt hier.";
        let spans = split_sentences(text);
        assert_eq!(spans.len(), 2);
        assert_spans_match(text, &spans);

        let text2 = "Es ist so üblich usw. Fertig.";
        let spans2 = split_sentences(text2);
        assert_spans_match(text2, &spans2);
    }

    #[test]
    fn keeps_ordinal_dates_whole() {
        let text = "Der Vertrag beginnt am 1. Januar und endet am 3. März 2024. Das war's.";
        let spans = split_sentences(text);
        assert_eq!(spans.len(), 2);
        assert_eq!(
            spans[0].text,
            "Der Vertrag beginnt am 1. Januar und endet am 3. März 2024."
        );
        assert_spans_match(text, &spans);
    }

    #[test]
    fn keeps_decimals_and_thousands_separators_whole() {
        let text = "Der Betrag liegt bei 3,5 Prozent von 1.000 Euro. Fertig.";
        let spans = split_sentences(text);
        assert_eq!(spans.len(), 2);
        assert_spans_match(text, &spans);
    }

    #[test]
    fn keeps_legal_references_whole() {
        let text = "Es gilt § 14 Abs. 4 S. 1 Nr. 5 UStG. Das ist entscheidend.";
        let spans = split_sentences(text);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].text, "Es gilt § 14 Abs. 4 S. 1 Nr. 5 UStG.");
        assert_spans_match(text, &spans);
    }

    #[test]
    fn keeps_citation_label_with_the_sentence_it_ends_adjacent_with_space() {
        let text = "Es ist seit 2019 in Kraft. [S2] Zweiter Satz.";
        let spans = split_sentences(text);
        assert_eq!(spans[0].text, "Es ist seit 2019 in Kraft. [S2]");
        assert_spans_match(text, &spans);
    }

    #[test]
    fn keeps_citation_label_directly_attached_without_space() {
        let text = "Es ist seit 2019 in Kraft.[S1][S3] Zweiter Satz.";
        let spans = split_sentences(text);
        assert_eq!(spans[0].text, "Es ist seit 2019 in Kraft.[S1][S3]");
        assert_spans_match(text, &spans);
    }

    #[test]
    fn keeps_citation_label_before_terminator() {
        let text = "Es ist seit 2019 in Kraft [S2]. Zweiter Satz.";
        let spans = split_sentences(text);
        assert_eq!(spans[0].text, "Es ist seit 2019 in Kraft [S2].");
        assert_spans_match(text, &spans);
    }

    #[test]
    fn keeps_closing_quotes_with_the_sentence() {
        let text = "Er sagte: \"Das ist geregelt.\" Dann ging er.";
        let spans = split_sentences(text);
        assert_eq!(spans[0].text, "Er sagte: \"Das ist geregelt.\"");
        assert_spans_match(text, &spans);
    }

    #[test]
    fn headings_and_list_items_are_their_own_units() {
        let text = "# Überschrift\n\n- Erster Punkt im Mietrecht\n- Zweiter Punkt\n1. Nummeriert";
        let spans = split_sentences(text);
        assert_eq!(spans.len(), 4);
        assert_eq!(spans[0].text, "# Überschrift");
        assert_eq!(spans[1].text, "- Erster Punkt im Mietrecht");
        assert_eq!(spans[2].text, "- Zweiter Punkt");
        assert_eq!(spans[3].text, "1. Nummeriert");
        assert_spans_match(text, &spans);
    }

    #[test]
    fn answer_consisting_only_of_a_list_has_no_prose_spans() {
        let text = "- Eins\n- Zwei\n- Drei";
        let spans = split_sentences(text);
        assert_eq!(spans.len(), 3);
        assert_spans_match(text, &spans);
    }

    #[test]
    fn table_rows_are_their_own_units() {
        let text = "| A | B |\n| 1 | 2 |";
        let spans = split_sentences(text);
        assert_eq!(spans.len(), 2);
        assert_spans_match(text, &spans);
    }

    #[test]
    fn fenced_code_blocks_are_skipped_entirely() {
        let text = "Vorher. Text.\n```\nlet x = 1.5;\nmehr code.\n```\nNachher.";
        let spans = split_sentences(text);
        assert!(spans.iter().all(|s| !s.text.contains("let x")));
        assert!(spans.iter().any(|s| s.text == "Nachher."));
        assert_spans_match(text, &spans);
    }

    #[test]
    fn handles_multibyte_characters_around_spans() {
        let text = "Die Kündigungsfrist beträgt drei Monate. Für Härtefälle gilt Anderes.";
        let spans = split_sentences(text);
        assert_eq!(spans.len(), 2);
        assert_spans_match(text, &spans);
    }

    // --- classify_uncited -------------------------------------------

    #[test]
    fn short_sentences_are_not_a_claim() {
        assert_eq!(
            classify_uncited("Kurz.", Mode::Research, false),
            Verdict::NotAClaim
        );
    }

    #[test]
    fn questions_are_not_a_claim() {
        let text = "Ist das wirklich schon seit dem Jahr 2019 so geregelt gewesen?";
        assert_eq!(
            classify_uncited(text, Mode::Research, false),
            Verdict::NotAClaim
        );
    }

    #[test]
    fn the_legal_footer_is_not_a_claim() {
        assert_eq!(
            classify_uncited(
                "Hinweis: Dies ist keine Rechtsberatung.",
                Mode::Legal,
                false
            ),
            Verdict::NotAClaim
        );
    }

    #[test]
    fn meta_transition_sentences_are_not_a_claim() {
        let text =
            "Zusammenfassend lässt sich sagen, dass die Kündigungsfrist drei Monate beträgt.";
        assert_eq!(
            classify_uncited(text, Mode::Research, false),
            Verdict::NotAClaim
        );
    }

    #[test]
    fn sentences_saying_the_sources_have_no_answer_are_not_a_claim() {
        let text =
            "Die bereitgestellten Ausschnitte enthalten dazu leider keine Angaben zu diesem Punkt.";
        assert_eq!(
            classify_uncited(text, Mode::Research, false),
            Verdict::NotAClaim
        );
    }

    #[test]
    fn a_real_uncited_claim_is_flagged() {
        let text = "Die Kündigungsfrist beträgt in jedem Fall drei volle Monate ab Zugang.";
        assert_eq!(
            classify_uncited(text, Mode::Research, false),
            Verdict::Uncited
        );
    }

    #[test]
    fn general_mode_with_empty_registry_marks_everything_as_not_a_claim() {
        let text = "Die Kündigungsfrist beträgt in jedem Fall drei volle Monate ab Zugang.";
        assert_eq!(
            classify_uncited(text, Mode::General, true),
            Verdict::NotAClaim
        );
        assert_eq!(
            classify_uncited(text, Mode::General, false),
            Verdict::Uncited
        );
    }

    // --- reply parsing / prompt building ------------------------------

    #[test]
    fn parses_fenced_json_reply() {
        let reply =
            "```json\n{\"results\":[{\"n\":1,\"verdict\":\"supported\",\"reason\":\"ok\"}]}\n```";
        let parsed = parse_reply(reply);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].n, 1);
        assert_eq!(parsed[0].verdict, Verdict::Supported);
    }

    #[test]
    fn parses_bare_array_reply() {
        let reply = "[{\"n\":1,\"verdict\":\"WEAK\"}]";
        let parsed = parse_reply(reply);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].verdict, Verdict::Weak);
    }

    #[test]
    fn parses_german_synonym_verdicts() {
        let reply = "{\"results\":[{\"n\":1,\"verdict\":\"ungedeckt\"}]}";
        let parsed = parse_reply(reply);
        assert_eq!(parsed[0].verdict, Verdict::Unsupported);
    }

    #[test]
    fn malformed_reply_parses_to_nothing() {
        assert!(parse_reply("not json at all").is_empty());
    }

    #[test]
    fn prompt_numbers_claims_and_caps_excerpts() {
        let check = SentenceCheck {
            start: 0,
            end: 1,
            text: "Satz eins [S1].".into(),
            labels: vec!["S1".into()],
            verdict: Verdict::Unchecked,
            note: None,
        };
        let long_text = "x".repeat(2000);
        let claim = Claim {
            check_idx: 0,
            text: check.text.clone(),
            evidence: vec![("S1".to_string(), long_text.clone())],
        };
        let prompt = build_user_prompt(&[&claim]);
        assert!(prompt.contains("1. Aussage: \"Satz eins [S1].\""));
        assert!(prompt.contains("[S1] "));
        assert!(!prompt.contains(&long_text));
        assert!(prompt.contains("results"));
    }

    #[test]
    fn batches_split_once_the_prompt_budget_is_exceeded() {
        // Each claim's evidence gets capped at EXCERPT_CAP chars, so to
        // cross MAX_PROMPT_CHARS we need enough claims, not one huge one.
        let evidence_text = "y".repeat(EXCERPT_CAP * 2);
        let claim_count = MAX_PROMPT_CHARS / EXCERPT_CAP + 5;
        let claims: Vec<Claim> = (0..claim_count)
            .map(|i| Claim {
                check_idx: i,
                text: format!("Satz {i} [S1]."),
                evidence: vec![("S1".to_string(), evidence_text.clone())],
            })
            .collect();
        let batches = batch_claims(&claims);
        assert!(
            batches.len() >= 2,
            "expected at least 2 batches, got {}",
            batches.len()
        );
        let total: usize = batches.iter().map(|b| b.len()).sum();
        assert_eq!(total, claim_count);
    }

    #[test]
    fn sigmoid_thresholds_pick_the_right_verdict() {
        assert!(sigmoid(5.0) >= 0.6);
        assert!(sigmoid(0.0) >= 0.2 && sigmoid(0.0) < 0.6);
        assert!(sigmoid(-5.0) < 0.2);
    }

    // --- model-check batching, splitting and salvage ------------------

    fn claim_with(check_idx: usize) -> Claim {
        Claim {
            check_idx,
            text: format!("Satz {check_idx} [S1]."),
            evidence: vec![("S1".to_string(), "Ausschnitt.".to_string())],
        }
    }

    #[tokio::test]
    async fn twenty_claims_are_sent_in_requests_of_at_most_eight() {
        let provider = Arc::new(MockProvider::new());
        let claims: Vec<Claim> = (0..20).map(claim_with).collect();
        let checker = ModelChecker {
            provider: provider.clone() as Arc<dyn LlmProvider>,
            model: "checker".into(),
            json_schema: false,
        };

        // No responses are scripted, so every attempt gets the mock's
        // default (empty) reply; the point of this test is request
        // shape, not settlement.
        let _settled = run_model_checks(&checker, &claims).await;

        let requests = provider.received_chat_requests();
        assert!(
            requests.len() >= 3,
            "expected at least 3 requests for 20 claims, got {}",
            requests.len()
        );
        for request in &requests {
            let user_msg = request
                .messages
                .iter()
                .find(|m| m.role == Role::User)
                .expect("a user message");
            let claim_count = user_msg.content.matches("Aussage:").count();
            assert!(
                claim_count <= MAX_CLAIMS_PER_BATCH,
                "a request carried {claim_count} claims"
            );
        }
    }

    #[tokio::test]
    async fn a_batch_that_fails_twice_is_split_and_settled_by_halves() {
        let provider = Arc::new(MockProvider::new());
        // The full batch of 4 fails both attempts...
        provider.push_response(ChatResponse {
            content: "".into(),
            ..Default::default()
        });
        provider.push_response(ChatResponse {
            content: "nicht einmal json".into(),
            ..Default::default()
        });
        // ...then each half of 2 succeeds.
        provider.push_response(ChatResponse {
            content:
                "{\"results\":[{\"n\":1,\"verdict\":\"supported\"},{\"n\":2,\"verdict\":\"weak\"}]}"
                    .into(),
            ..Default::default()
        });
        provider.push_response(ChatResponse {
            content:
                "{\"results\":[{\"n\":1,\"verdict\":\"unsupported\"},{\"n\":2,\"verdict\":\"supported\"}]}"
                    .into(),
            ..Default::default()
        });

        let claims: Vec<Claim> = (0..4).map(claim_with).collect();
        let checker = ModelChecker {
            provider: provider.clone() as Arc<dyn LlmProvider>,
            model: "checker".into(),
            json_schema: false,
        };
        let settled = run_model_checks(&checker, &claims).await;

        assert_eq!(settled.len(), 4);
        assert_eq!(settled.get(&0).unwrap().0, Verdict::Supported);
        assert_eq!(settled.get(&1).unwrap().0, Verdict::Weak);
        assert_eq!(settled.get(&2).unwrap().0, Verdict::Unsupported);
        assert_eq!(settled.get(&3).unwrap().0, Verdict::Supported);
        assert_eq!(provider.received_chat_requests().len(), 4);
    }

    #[tokio::test]
    async fn truncated_json_salvages_the_complete_results_before_the_cut() {
        let provider = Arc::new(MockProvider::new());
        provider.push_response(ChatResponse {
            content: "{\"results\":[{\"n\":1,\"verdict\":\"supported\"},{\"n\":2,\"verdict\":\"weak\"},{\"n\":3,\"verd".into(),
            ..Default::default()
        });

        let claims: Vec<Claim> = (0..3).map(claim_with).collect();
        let checker = ModelChecker {
            provider: provider.clone() as Arc<dyn LlmProvider>,
            model: "checker".into(),
            json_schema: false,
        };
        let settled = run_model_checks(&checker, &claims).await;

        assert_eq!(settled.get(&0).unwrap().0, Verdict::Supported);
        assert_eq!(settled.get(&1).unwrap().0, Verdict::Weak);
        assert!(!settled.contains_key(&2));
        // Both claims were recovered from a single reply: no retry or
        // split was needed.
        assert_eq!(provider.received_chat_requests().len(), 1);
    }

    #[tokio::test]
    async fn provider_errors_on_every_attempt_leave_claims_unchecked_without_panicking() {
        let provider = Arc::new(MockProvider::new());
        for _ in 0..8 {
            provider.push_response_error(LlmError::Timeout);
        }

        let claims: Vec<Claim> = (0..4).map(claim_with).collect();
        let checker = ModelChecker {
            provider: provider.clone() as Arc<dyn LlmProvider>,
            model: "checker".into(),
            json_schema: false,
        };
        let settled = run_model_checks(&checker, &claims).await;

        assert!(settled.is_empty());
    }

    // --- verify_answer end to end -------------------------------------

    fn entry(label: &str, chunk_id: &str) -> CitationEntry {
        CitationEntry {
            label: label.to_string(),
            chunk_id: chunk_id.to_string(),
            source_id: "src-1".to_string(),
            source_title: "Mietrecht Skript".to_string(),
            source_kind: "pdf".to_string(),
            page_from: Some(1),
            page_to: Some(1),
            section: None,
            url: None,
        }
    }

    struct FixedReranker {
        scores: Vec<f32>,
    }

    #[async_trait]
    impl Reranker for FixedReranker {
        fn id(&self) -> String {
            "fixed".into()
        }

        async fn rerank(&self, _query: &str, documents: Vec<String>) -> anyhow::Result<Vec<f32>> {
            Ok(self.scores.iter().take(documents.len()).copied().collect())
        }
    }

    #[tokio::test]
    async fn model_check_maps_all_three_verdicts() {
        let provider = Arc::new(MockProvider::new());
        provider.push_response(ChatResponse {
            content: "{\"results\":[{\"n\":1,\"verdict\":\"supported\"},{\"n\":2,\"verdict\":\"weak\"},{\"n\":3,\"verdict\":\"unsupported\"}]}".into(),
            ..Default::default()
        });

        let entries = vec![entry("S1", "c1"), entry("S2", "c2"), entry("S3", "c3")];
        let mut chunk_texts = HashMap::new();
        chunk_texts.insert("c1".to_string(), "Text eins.".to_string());
        chunk_texts.insert("c2".to_string(), "Text zwei.".to_string());
        chunk_texts.insert("c3".to_string(), "Text drei.".to_string());

        let answer = "Erste Aussage [S1]. Zweite Aussage [S2]. Dritte Aussage [S3].";
        let report = verify_answer(VerifyInput {
            answer,
            mode: Mode::Research,
            entries: &entries,
            chunk_texts: &chunk_texts,
            checker: Some(ModelChecker {
                provider: provider.clone() as Arc<dyn LlmProvider>,
                model: "checker".into(),
                json_schema: false,
            }),
            reranker: None,
        })
        .await;

        assert_eq!(report.method, "model");
        let verdicts: Vec<Verdict> = report.sentences.iter().map(|s| s.verdict).collect();
        assert_eq!(
            verdicts,
            vec![Verdict::Supported, Verdict::Weak, Verdict::Unsupported]
        );
    }

    #[tokio::test]
    async fn malformed_first_reply_triggers_a_second_attempt() {
        let provider = Arc::new(MockProvider::new());
        provider.push_response(ChatResponse {
            content: "nicht einmal json".into(),
            ..Default::default()
        });
        provider.push_response(ChatResponse {
            content: "{\"results\":[{\"n\":1,\"verdict\":\"supported\"}]}".into(),
            ..Default::default()
        });

        let entries = vec![entry("S1", "c1")];
        let mut chunk_texts = HashMap::new();
        chunk_texts.insert("c1".to_string(), "Text eins.".to_string());

        let answer = "Eine Aussage [S1].";
        let report = verify_answer(VerifyInput {
            answer,
            mode: Mode::Research,
            entries: &entries,
            chunk_texts: &chunk_texts,
            checker: Some(ModelChecker {
                provider: provider.clone() as Arc<dyn LlmProvider>,
                model: "checker".into(),
                json_schema: false,
            }),
            reranker: None,
        })
        .await;

        assert_eq!(provider.received_chat_requests().len(), 2);
        assert_eq!(report.sentences[0].verdict, Verdict::Supported);
    }

    #[tokio::test]
    async fn reranker_settles_a_claim_the_model_stayed_silent_on() {
        let provider = Arc::new(MockProvider::new());
        provider.push_response(ChatResponse {
            content: "{\"results\":[]}".into(),
            ..Default::default()
        });
        provider.push_response(ChatResponse {
            content: "{\"results\":[]}".into(),
            ..Default::default()
        });

        let entries = vec![entry("S1", "c1")];
        let mut chunk_texts = HashMap::new();
        chunk_texts.insert("c1".to_string(), "Text eins.".to_string());

        let answer = "Eine Aussage [S1].";
        let report = verify_answer(VerifyInput {
            answer,
            mode: Mode::Research,
            entries: &entries,
            chunk_texts: &chunk_texts,
            checker: Some(ModelChecker {
                provider: provider.clone() as Arc<dyn LlmProvider>,
                model: "checker".into(),
                json_schema: false,
            }),
            reranker: Some(Arc::new(FixedReranker { scores: vec![3.0] }) as Arc<dyn Reranker>),
        })
        .await;

        assert_eq!(report.method, "reranker");
        assert_eq!(report.sentences[0].verdict, Verdict::Supported);
    }

    #[tokio::test]
    async fn no_checker_and_no_reranker_leaves_claims_unchecked() {
        let entries = vec![entry("S1", "c1")];
        let mut chunk_texts = HashMap::new();
        chunk_texts.insert("c1".to_string(), "Text eins.".to_string());

        let answer = "Eine Aussage [S1].";
        let report = verify_answer(VerifyInput {
            answer,
            mode: Mode::Research,
            entries: &entries,
            chunk_texts: &chunk_texts,
            checker: None,
            reranker: None,
        })
        .await;

        assert_eq!(report.method, "none");
        assert_eq!(report.sentences[0].verdict, Verdict::Unchecked);
    }

    #[tokio::test]
    async fn missing_chunk_text_leaves_the_claim_unchecked_with_a_note() {
        let entries = vec![entry("S1", "c1")];
        let chunk_texts = HashMap::new();

        let answer = "Eine Aussage [S1].";
        let report = verify_answer(VerifyInput {
            answer,
            mode: Mode::Research,
            entries: &entries,
            chunk_texts: &chunk_texts,
            checker: None,
            reranker: None,
        })
        .await;

        assert_eq!(report.sentences[0].verdict, Verdict::Unchecked);
        assert!(report.sentences[0].note.is_some());
    }

    #[tokio::test]
    async fn uncited_factual_sentence_is_flagged_without_any_checker() {
        let entries = vec![entry("S1", "c1")];
        let chunk_texts = HashMap::new();
        let answer = "Die Kündigungsfrist beträgt in jedem Fall drei volle Monate ab Zugang.";
        let report = verify_answer(VerifyInput {
            answer,
            mode: Mode::Research,
            entries: &entries,
            chunk_texts: &chunk_texts,
            checker: None,
            reranker: None,
        })
        .await;
        assert_eq!(report.counts.uncited, 1);
    }

    #[test]
    fn marker_only_fragment_detection_ignores_labels_marker_page_notes_and_punctuation() {
        assert!(is_marker_only_fragment("[sinngemäß] [S8] (S. 5)."));
        assert!(is_marker_only_fragment("…"));
        assert!(!is_marker_only_fragment("Text [sinngemäß] [S8] (S. 5)."));
    }

    #[tokio::test]
    async fn a_marker_only_fragment_is_not_a_claim_and_its_label_joins_the_preceding_claim() {
        let entries = vec![entry("S1", "c1"), entry("S8", "c2")];
        let mut chunk_texts = HashMap::new();
        chunk_texts.insert(
            "c1".to_string(),
            "Die Stadt wird spürbar wärmer.".to_string(),
        );
        chunk_texts.insert("c2".to_string(), "Zusätzliche Belegstelle.".to_string());

        // The second "sentence" is only leftover markup from quote
        // verification (a quote that lost its quotation marks, plus its
        // citation and page note) - carrying its own label [S8] but no
        // claim of its own.
        let answer = "Die Stadt wird wärmer [S1]. [sinngemäß] [S8] (S. 5).";
        let report = verify_answer(VerifyInput {
            answer,
            mode: Mode::Research,
            entries: &entries,
            chunk_texts: &chunk_texts,
            checker: None,
            reranker: None,
        })
        .await;

        assert_eq!(report.sentences.len(), 2, "report was: {report:?}");
        assert_eq!(
            report.sentences[0].labels,
            vec!["S1".to_string(), "S8".to_string()],
            "the fragment's label must join the preceding claim"
        );
        assert_ne!(report.sentences[0].verdict, Verdict::NotAClaim);
        assert_eq!(report.sentences[1].verdict, Verdict::NotAClaim);
    }

    #[tokio::test]
    async fn plain_general_chat_without_sources_has_no_marks() {
        let entries: Vec<CitationEntry> = Vec::new();
        let chunk_texts = HashMap::new();
        let answer = "Hallo, wie kann ich dir heute mit deinem Projekt oder Vorhaben helfen?";
        let report = verify_answer(VerifyInput {
            answer,
            mode: Mode::General,
            entries: &entries,
            chunk_texts: &chunk_texts,
            checker: None,
            reranker: None,
        })
        .await;
        assert_eq!(report.counts.uncited, 0);
        assert!(report
            .sentences
            .iter()
            .all(|s| s.verdict == Verdict::NotAClaim));
    }
}
