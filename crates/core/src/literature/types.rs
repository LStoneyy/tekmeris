//! Shared types for literature search: one normalised record per
//! paper/book/etc, built from whichever providers found it, so merge and
//! de-duplication can compare records across providers.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LitAuthor {
    pub family: Option<String>,
    pub given: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LitKind {
    Article,
    Book,
    Chapter,
    Thesis,
    Report,
    Preprint,
    #[default]
    Other,
}

/// One hit from a literature provider (or the merged result of several).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct LitRecord {
    pub title: String,
    #[serde(default)]
    pub authors: Vec<LitAuthor>,
    pub year: Option<i32>,
    /// Normalised: lower-case, without the `https://doi.org/` prefix.
    pub doi: Option<String>,
    pub venue: Option<String>,
    pub volume: Option<String>,
    pub issue: Option<String>,
    pub pages: Option<String>,
    pub publisher: Option<String>,
    #[serde(default)]
    pub kind: LitKind,
    pub abstract_text: Option<String>,
    /// The landing page, not a PDF.
    pub url: Option<String>,
    pub oa_pdf_url: Option<String>,
    pub cited_by: Option<u32>,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub provider_ids: BTreeMap<String, String>,
}

/// Normalises a DOI for comparison: lower-case, with a leading
/// `https://doi.org/` / `http://doi.org/` / `doi.org/` prefix stripped.
/// Everything else (including a bare `10.xxxx/...` DOI) is returned
/// lower-cased and trimmed.
pub fn normalize_doi(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let stripped = lower
        .strip_prefix("https://doi.org/")
        .or_else(|| lower.strip_prefix("http://doi.org/"))
        .or_else(|| lower.strip_prefix("doi.org/"))
        .unwrap_or(&lower);
    stripped.trim().to_string()
}

/// Normalises a title for the fallback (no-DOI) de-duplication key:
/// lower-case, alphanumeric characters only.
pub fn normalize_title(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_doi_strips_the_https_prefix_and_lowercases() {
        assert_eq!(
            normalize_doi("https://doi.org/10.1234/ABC.2020"),
            "10.1234/abc.2020"
        );
    }

    #[test]
    fn normalize_doi_strips_bare_doi_org_prefix() {
        assert_eq!(normalize_doi("doi.org/10.1/X"), "10.1/x");
    }

    #[test]
    fn normalize_doi_leaves_a_bare_doi_untouched_besides_case() {
        assert_eq!(normalize_doi(" 10.1/X "), "10.1/x");
    }

    #[test]
    fn normalize_title_keeps_only_lowercase_alphanumerics() {
        assert_eq!(
            normalize_title("The Climate of Cities: A Study!"),
            "theclimateofcitiesastudy"
        );
    }
}
