//! Stable citation labels (`[S1]`, `[S2]`, …) for one chat: every chunk
//! that gets shown to the model is registered here once and always keeps
//! the same label afterwards, so the model can safely refer back to it
//! across turns.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CitationEntry {
    pub label: String,
    pub chunk_id: String,
    pub source_id: String,
    pub source_title: String,
    pub source_kind: String,
    pub page_from: Option<i64>,
    pub page_to: Option<i64>,
    pub section: Option<String>,
    pub url: Option<String>,
}

fn label_number(label: &str) -> Option<usize> {
    label.strip_prefix('S')?.parse().ok()
}

#[derive(Debug, Default)]
pub struct CitationRegistry {
    next_n: usize,
    seed_max: usize,
    by_chunk: HashMap<String, String>,
    entries: HashMap<String, CitationEntry>,
}

impl CitationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a registry that already knows about every citation used
    /// earlier in the chat, so the next label picks up right after the
    /// highest `S<n>` among `existing` instead of starting over at 1.
    pub fn seeded(existing: Vec<CitationEntry>) -> Self {
        let mut registry = Self::new();
        let mut max_n = 0usize;
        for entry in existing {
            if let Some(n) = label_number(&entry.label) {
                max_n = max_n.max(n);
            }
            registry
                .by_chunk
                .insert(entry.chunk_id.clone(), entry.label.clone());
            registry.entries.insert(entry.label.clone(), entry);
        }
        registry.next_n = max_n;
        registry.seed_max = max_n;
        registry
    }

    /// Returns the label for `chunk_id`, reusing the existing one if this
    /// chunk was already cited in this chat, or assigning (and storing)
    /// the next free one. `build` is only called the first time: it
    /// supplies the entry's metadata, the label field is filled in here.
    pub fn label_for(&mut self, chunk_id: &str, build: impl FnOnce() -> CitationEntry) -> String {
        if let Some(label) = self.by_chunk.get(chunk_id) {
            return label.clone();
        }
        self.next_n += 1;
        let label = format!("S{}", self.next_n);
        let mut entry = build();
        entry.label = label.clone();
        self.by_chunk.insert(chunk_id.to_string(), label.clone());
        self.entries.insert(label.clone(), entry);
        label
    }

    pub fn get(&self, label: &str) -> Option<&CitationEntry> {
        self.entries.get(label)
    }

    /// All entries, ordered by label number (`S1`, `S2`, …).
    pub fn entries(&self) -> Vec<CitationEntry> {
        let mut out: Vec<CitationEntry> = self.entries.values().cloned().collect();
        out.sort_by_key(|e| label_number(&e.label).unwrap_or(0));
        out
    }

    /// Entries added since `seeded` was called (or all of them, for a
    /// registry built with `new`), ordered by label number.
    pub fn new_since_seed(&self) -> Vec<CitationEntry> {
        let mut out: Vec<CitationEntry> = self
            .entries
            .values()
            .filter(|e| {
                label_number(&e.label)
                    .map(|n| n > self.seed_max)
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        out.sort_by_key(|e| label_number(&e.label).unwrap_or(0));
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NormalizedAnswer {
    pub text: String,
    pub used: Vec<String>,
    pub unknown: Vec<String>,
}

fn find_close(chars: &[char], start: usize, close: char) -> Option<usize> {
    chars[start..]
        .iter()
        .position(|&c| c == close)
        .map(|p| start + p)
}

fn is_label_token(s: &str) -> bool {
    let mut chars = s.chars();
    if chars.next() != Some('S') {
        return false;
    }
    let rest: Vec<char> = chars.collect();
    !rest.is_empty() && rest.iter().all(|c| c.is_ascii_digit())
}

/// Splits the inside of a `[...]`/`【...】` group into the label tokens it
/// contains (comma- or whitespace-separated), dropping anything that
/// doesn't look like `S<digits>`.
fn split_labels(inner: &str) -> Vec<String> {
    inner
        .split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| is_label_token(s))
        .map(str::to_string)
        .collect()
}

/// Finds every citation label in `text`, in the order they appear.
/// Recognises `[S12]`, `[S1, S2]`, `[S1][S2]` and the full-width
/// `【S1】` form models sometimes produce. `(S1)` is deliberately not
/// treated as a citation: parentheses are never a citation marker here.
pub fn extract_labels(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let close = match chars[i] {
            '[' => ']',
            '【' => '】',
            _ => {
                i += 1;
                continue;
            }
        };
        match find_close(&chars, i + 1, close) {
            Some(end) => {
                let inner: String = chars[i + 1..end].iter().collect();
                out.extend(split_labels(&inner));
                i = end + 1;
            }
            None => i += 1,
        }
    }
    out
}

/// Rewrites `text` so every recognised citation group becomes the
/// canonical `[S1][S2]` form, dropping any label that isn't in
/// `registry` (collected in `unknown` instead of `used`). Everything
/// that isn't a recognised citation group — including `(S1)` — is left
/// untouched.
pub fn normalize_citations(text: &str, registry: &CitationRegistry) -> NormalizedAnswer {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut used = Vec::new();
    let mut used_seen = std::collections::HashSet::new();
    let mut unknown = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let close = match chars[i] {
            '[' => Some(']'),
            '【' => Some('】'),
            _ => None,
        };
        let Some(close) = close else {
            out.push(chars[i]);
            i += 1;
            continue;
        };
        match find_close(&chars, i + 1, close) {
            Some(end) => {
                let inner: String = chars[i + 1..end].iter().collect();
                let tokens = split_labels(&inner);
                if tokens.is_empty() {
                    // Not a citation group (e.g. `[note]`): keep as is.
                    out.push(chars[i]);
                    i += 1;
                    continue;
                }
                for token in tokens {
                    if registry.get(&token).is_some() {
                        out.push('[');
                        out.push_str(&token);
                        out.push(']');
                        if used_seen.insert(token.clone()) {
                            used.push(token);
                        }
                    } else {
                        unknown.push(token);
                    }
                }
                i = end + 1;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    NormalizedAnswer {
        text: out,
        used,
        unknown,
    }
}

/// Default cap on how much chunk text goes into one excerpt block, so a
/// single long chunk can't blow out the context budget.
pub const DEFAULT_EXCERPT_CHAR_CAP: usize = 1800;

/// Cuts `text` down to at most `max_chars` characters, preferring to end
/// on a sentence boundary, falling back to a word boundary, always on a
/// UTF-8 char boundary, and appending `…` when anything was cut.
pub fn truncate_excerpt(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let truncated: String = text.chars().take(max_chars).collect();
    if let Some(pos) = truncated.rfind(['.', '!', '?']) {
        if pos > 0 {
            return format!("{}…", &truncated[..=pos]);
        }
    }
    if let Some(pos) = truncated.rfind(char::is_whitespace) {
        let word_cut = truncated[..pos].trim_end();
        if !word_cut.is_empty() {
            return format!("{word_cut}…");
        }
    }
    format!("{truncated}…")
}

fn page_range(page_from: Option<i64>, page_to: Option<i64>) -> Option<String> {
    match (page_from, page_to) {
        (Some(from), Some(to)) if from != to => Some(format!("S. {from}–{to}")),
        (Some(from), _) => Some(format!("S. {from}")),
        (None, Some(to)) => Some(format!("S. {to}")),
        (None, None) => None,
    }
}

fn location_parts(entry: &CitationEntry) -> Vec<String> {
    if entry.source_kind == "web" {
        let host = entry
            .url
            .as_deref()
            .and_then(|u| url::Url::parse(u).ok())
            .and_then(|parsed| parsed.host_str().map(str::to_string));
        return host.into_iter().collect();
    }
    let mut parts = Vec::new();
    if let Some(pages) = page_range(entry.page_from, entry.page_to) {
        parts.push(pages);
    }
    if let Some(section) = &entry.section {
        parts.push(section.clone());
    }
    parts
}

/// Renders one excerpt block: a header (`[S3] Titel — S. 12–13 —
/// Abschnitt`, parts omitted when unknown, host instead of pages for web
/// sources) followed by the (possibly truncated) chunk text.
fn format_one_excerpt(entry: &CitationEntry, text: &str) -> String {
    let mut parts = vec![format!("[{}] {}", entry.label, entry.source_title)];
    parts.extend(location_parts(entry));
    let header = parts.join(" — ");
    let body = truncate_excerpt(text, DEFAULT_EXCERPT_CHAR_CAP);
    format!("{header}\n{body}")
}

/// Builds the context block handed to the model: one excerpt per entry,
/// separated by a blank line.
pub fn format_excerpts(entries_with_text: &[(CitationEntry, String)]) -> String {
    entries_with_text
        .iter()
        .map(|(entry, text)| format_one_excerpt(entry, text))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(label: &str, chunk_id: &str) -> CitationEntry {
        CitationEntry {
            label: label.to_string(),
            chunk_id: chunk_id.to_string(),
            source_id: "src-1".to_string(),
            source_title: "Mietrecht Skript".to_string(),
            source_kind: "pdf".to_string(),
            page_from: Some(12),
            page_to: Some(13),
            section: Some("Kündigungsfristen".to_string()),
            url: None,
        }
    }

    #[test]
    fn label_for_is_stable_for_the_same_chunk() {
        let mut registry = CitationRegistry::new();
        let a = registry.label_for("chunk-1", || entry("", "chunk-1"));
        let b = registry.label_for("chunk-1", || entry("", "chunk-1"));
        assert_eq!(a, "S1");
        assert_eq!(a, b);
    }

    #[test]
    fn label_for_assigns_increasing_labels_for_new_chunks() {
        let mut registry = CitationRegistry::new();
        let a = registry.label_for("chunk-1", || entry("", "chunk-1"));
        let b = registry.label_for("chunk-2", || entry("", "chunk-2"));
        assert_eq!(a, "S1");
        assert_eq!(b, "S2");
    }

    #[test]
    fn seeded_continues_numbering_after_the_highest_existing_label() {
        let existing = vec![entry("S1", "chunk-1"), entry("S3", "chunk-3")];
        let mut registry = CitationRegistry::seeded(existing);
        let next = registry.label_for("chunk-9", || entry("", "chunk-9"));
        assert_eq!(next, "S4");
    }

    #[test]
    fn seeded_reuses_the_label_of_an_already_known_chunk() {
        let existing = vec![entry("S1", "chunk-1")];
        let mut registry = CitationRegistry::seeded(existing);
        let label = registry.label_for("chunk-1", || entry("", "chunk-1"));
        assert_eq!(label, "S1");
    }

    #[test]
    fn new_since_seed_only_lists_labels_added_after_seeding() {
        let existing = vec![entry("S1", "chunk-1")];
        let mut registry = CitationRegistry::seeded(existing);
        registry.label_for("chunk-2", || entry("", "chunk-2"));
        let new_entries = registry.new_since_seed();
        assert_eq!(new_entries.len(), 1);
        assert_eq!(new_entries[0].label, "S2");
    }

    #[test]
    fn entries_are_ordered_by_label_number() {
        let mut registry = CitationRegistry::new();
        registry.label_for("c", || entry("", "c"));
        registry.label_for("a", || entry("", "a"));
        registry.label_for("b", || entry("", "b"));
        let labels: Vec<String> = registry.entries().into_iter().map(|e| e.label).collect();
        assert_eq!(labels, vec!["S1", "S2", "S3"]);
    }

    #[test]
    fn extract_labels_finds_standard_and_tolerant_forms() {
        let text = "Das Mietrecht ist streng [S1]. Mehrere Belege [S2, S3] und [S4][S5], außerdem 【S6】. Aber (S7) ist kein Beleg.";
        let labels = extract_labels(text);
        assert_eq!(labels, vec!["S1", "S2", "S3", "S4", "S5", "S6"]);
    }

    #[test]
    fn extract_labels_ignores_non_label_brackets() {
        let labels = extract_labels("Siehe [Anhang] für Details, nicht [S1].");
        assert_eq!(labels, vec!["S1"]);
    }

    #[test]
    fn normalize_citations_rewrites_tolerant_forms_and_drops_unknown_labels() {
        let mut registry = CitationRegistry::new();
        registry.label_for("chunk-1", || entry("", "chunk-1"));
        registry.label_for("chunk-2", || entry("", "chunk-2"));

        let text = "Kündigungsfristen sind geregelt [S1, S2]. Das ist unbelegt [S9]. Siehe auch (S1) im Text.";
        let normalized = normalize_citations(text, &registry);

        assert_eq!(
            normalized.text,
            "Kündigungsfristen sind geregelt [S1][S2]. Das ist unbelegt . Siehe auch (S1) im Text."
        );
        assert_eq!(normalized.used, vec!["S1", "S2"]);
        assert_eq!(normalized.unknown, vec!["S9"]);
    }

    #[test]
    fn normalize_citations_deduplicates_used_labels_keeping_first_appearance_order() {
        let mut registry = CitationRegistry::new();
        registry.label_for("chunk-1", || entry("", "chunk-1"));
        registry.label_for("chunk-2", || entry("", "chunk-2"));

        let text = "Erstens [S1][S2]. Und nochmal [S2][S1].";
        let normalized = normalize_citations(text, &registry);

        assert_eq!(normalized.used, vec!["S1", "S2"]);
    }

    #[test]
    fn normalize_citations_keeps_non_citation_brackets_untouched() {
        let registry = CitationRegistry::new();
        let text = "Siehe [Anhang A] für Details.";
        let normalized = normalize_citations(text, &registry);
        assert_eq!(normalized.text, text);
        assert!(normalized.used.is_empty());
        assert!(normalized.unknown.is_empty());
    }

    #[test]
    fn format_excerpts_renders_page_range_and_section() {
        let e = entry("S3", "chunk-3");
        let out = format_excerpts(&[(e, "Der Vermieter muss kündigen.".to_string())]);
        assert_eq!(
            out,
            "[S3] Mietrecht Skript — S. 12–13 — Kündigungsfristen\nDer Vermieter muss kündigen."
        );
    }

    #[test]
    fn format_excerpts_renders_single_page_without_range() {
        let mut e = entry("S1", "chunk-1");
        e.page_to = Some(12);
        e.section = None;
        let out = format_excerpts(&[(e, "Text".to_string())]);
        assert_eq!(out, "[S1] Mietrecht Skript — S. 12\nText");
    }

    #[test]
    fn format_excerpts_shows_host_for_web_sources() {
        let mut e = entry("S1", "chunk-1");
        e.source_kind = "web".to_string();
        e.page_from = None;
        e.page_to = None;
        e.section = None;
        e.url = Some("https://example.com/artikel/123".to_string());
        let out = format_excerpts(&[(e, "Text".to_string())]);
        assert_eq!(out, "[S1] Mietrecht Skript — example.com\nText");
    }

    #[test]
    fn format_excerpts_separates_blocks_with_a_blank_line() {
        let a = entry("S1", "chunk-1");
        let b = entry("S2", "chunk-2");
        let out = format_excerpts(&[(a, "Eins".to_string()), (b, "Zwei".to_string())]);
        assert!(out.contains("\n\n[S2]"));
    }

    #[test]
    fn truncate_excerpt_cuts_at_sentence_boundary() {
        let text = "Erster Satz ist hier. Zweiter Satz geht noch viel weiter als der erste und wird abgeschnitten.";
        let out = truncate_excerpt(text, 30);
        assert_eq!(out, "Erster Satz ist hier.…");
    }

    #[test]
    fn truncate_excerpt_cuts_at_word_boundary_without_sentence_end() {
        let text = "einzelner sehr langer satz ohne jeden punkt der weitergeht und weitergeht";
        let out = truncate_excerpt(text, 20);
        assert_eq!(out, "einzelner sehr…");
    }

    #[test]
    fn truncate_excerpt_respects_utf8_char_boundaries() {
        let text = "ä".repeat(50);
        let out = truncate_excerpt(&text, 10);
        assert!(out.starts_with(&"ä".repeat(10)));
        assert!(out.ends_with('…'));
    }

    #[test]
    fn truncate_excerpt_keeps_short_text_unchanged() {
        let text = "Kurzer Text.";
        assert_eq!(truncate_excerpt(text, 100), text);
    }
}
