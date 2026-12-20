//! Scoring for the evidence eval: did the answer cite the right page of
//! the right source, and does its text contain what it must to count as
//! factually right. Kept free of any networking or database code so it
//! can be unit tested on its own.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tekmeris_core::harness::citations::CitationEntry;

/// One eval question, as stored in `eval/questions.json`.
#[derive(Debug, Clone, Deserialize)]
pub struct Question {
    pub id: String,
    pub question: String,
    /// File name of the expected source, e.g. `"stadtklima.pdf"`.
    pub source: String,
    pub page: i64,
    pub answer_contains: Vec<ContainsCondition>,
    #[serde(default)]
    #[allow(dead_code)]
    pub note: String,
}

/// One `answer_contains` entry: either a single string the answer must
/// contain, or a list of alternatives where any one of them is enough.
/// Every entry in `Question::answer_contains` must hold (AND), and
/// within a nested list only one alternative has to match (OR).
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ContainsCondition {
    One(String),
    AnyOf(Vec<String>),
}

impl ContainsCondition {
    fn is_met_by(&self, answer_lower: &str) -> bool {
        match self {
            ContainsCondition::One(s) => answer_lower.contains(&s.to_lowercase()),
            ContainsCondition::AnyOf(alternatives) => alternatives
                .iter()
                .any(|s| answer_lower.contains(&s.to_lowercase())),
        }
    }
}

/// Loads the ten questions from `eval/questions.json`.
pub fn load_questions(path: &Path) -> anyhow::Result<Vec<Question>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| anyhow::anyhow!("could not read {}: {e}", path.display()))?;
    let questions: Vec<Question> = serde_json::from_str(&text)
        .map_err(|e| anyhow::anyhow!("could not parse {}: {e}", path.display()))?;
    Ok(questions)
}

/// A used citation, trimmed to what scoring needs: which source and
/// which pages it points at.
#[derive(Debug, Clone, Serialize)]
pub struct CitedPage {
    pub source_title: String,
    pub page_from: Option<i64>,
    pub page_to: Option<i64>,
}

impl From<&CitationEntry> for CitedPage {
    fn from(entry: &CitationEntry) -> Self {
        Self {
            source_title: entry.source_title.clone(),
            page_from: entry.page_from,
            page_to: entry.page_to,
        }
    }
}

/// The file stem a question's `source` field names, e.g. `"stadtklima"`
/// for `"stadtklima.pdf"`, lower-cased for a case-insensitive match
/// against a citation's `source_title` (which the upload endpoint sets
/// from the uploaded file's stem).
fn source_stem(source: &str) -> String {
    Path::new(source)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(source)
        .to_lowercase()
}

/// Whether `page` falls inside a citation's page range. A citation with
/// only `page_from` set (a single-page chunk) matches that one page; a
/// citation with neither bound set never matches.
fn page_in_range(page: i64, page_from: Option<i64>, page_to: Option<i64>) -> bool {
    match (page_from, page_to) {
        (Some(from), Some(to)) => page >= from && page <= to,
        (Some(from), None) => page == from,
        _ => false,
    }
}

/// Whether at least one of `used` points at the question's expected
/// source and names its expected page exactly (`page_from == page_to ==`
/// the expected page). Chunks never cross a page boundary, so a correct
/// citation should always be this exact; a citation whose range merely
/// covers the expected page without naming it exactly does not count
/// here, see [`citation_page_in_range`] for that looser check.
pub fn citation_ok(question: &Question, used: &[CitedPage]) -> bool {
    let expected_stem = source_stem(&question.source);
    used.iter().any(|cited| {
        cited.source_title.to_lowercase() == expected_stem
            && cited.page_from == Some(question.page)
            && cited.page_to == Some(question.page)
    })
}

/// The previous, looser version of [`citation_ok`]: true if at least one
/// used citation names the expected source and its page range merely
/// covers the expected page (a range, or just one bound known). Kept as
/// a separately reported field so the eval can still distinguish "close
/// but not page-exact" from "wrong source entirely".
pub fn citation_page_in_range(question: &Question, used: &[CitedPage]) -> bool {
    let expected_stem = source_stem(&question.source);
    used.iter().any(|cited| {
        cited.source_title.to_lowercase() == expected_stem
            && page_in_range(question.page, cited.page_from, cited.page_to)
    })
}

/// Whether `answer` contains everything `question.answer_contains`
/// requires, case-insensitively.
pub fn answer_ok(question: &Question, answer: &str) -> bool {
    let lower = answer.to_lowercase();
    question
        .answer_contains
        .iter()
        .all(|condition| condition.is_met_by(&lower))
}

/// Outcome of running one question through the pipeline.
#[derive(Debug, Clone, Serialize)]
pub struct QuestionResult {
    pub id: String,
    pub pass: bool,
    pub citation_ok: bool,
    /// The looser, pre-page-exact check: true if a used citation's page
    /// range merely covers the expected page. Reported alongside
    /// `citation_ok` so a "close but not exact" miss is visible.
    pub citation_page_in_range: bool,
    pub answer_ok: bool,
    pub cited_pages: Vec<CitedPage>,
    pub used_labels: Vec<String>,
    pub verified_count: usize,
    pub tool_run_count: usize,
    pub duration_ms: u64,
    pub answer: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Scores one question's turn. `error` is `Some` when the turn itself
/// failed (provider error, timeout, ...), in which case the question
/// never passes regardless of what partial text came back.
#[allow(clippy::too_many_arguments)]
pub fn score(
    question: &Question,
    answer: &str,
    cited_pages: Vec<CitedPage>,
    used_labels: Vec<String>,
    verified_count: usize,
    tool_run_count: usize,
    duration_ms: u64,
    error: Option<String>,
) -> QuestionResult {
    let citation_ok = error.is_none() && citation_ok(question, &cited_pages);
    let citation_page_in_range = error.is_none() && citation_page_in_range(question, &cited_pages);
    let answer_ok = error.is_none() && answer_ok(question, answer);
    QuestionResult {
        id: question.id.clone(),
        pass: citation_ok && answer_ok,
        citation_ok,
        citation_page_in_range,
        answer_ok,
        cited_pages,
        used_labels,
        verified_count,
        tool_run_count,
        duration_ms,
        answer: answer.to_string(),
        error,
    }
}

/// The full eval report: every question's result plus the pass count.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub results: Vec<QuestionResult>,
    pub passed: usize,
    pub total: usize,
}

pub fn summarize(results: Vec<QuestionResult>) -> Report {
    let passed = results.iter().filter(|r| r.pass).count();
    let total = results.len();
    Report {
        results,
        passed,
        total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question() -> Question {
        Question {
            id: "q01".into(),
            question: "Frage?".into(),
            source: "stadtklima.pdf".into(),
            page: 3,
            answer_contains: vec![
                ContainsCondition::AnyOf(vec!["14 Minuten".into(), "vierzehn Minuten".into()]),
                ContainsCondition::One("Santos".into()),
            ],
            note: String::new(),
        }
    }

    fn cited(title: &str, from: Option<i64>, to: Option<i64>) -> CitedPage {
        CitedPage {
            source_title: title.into(),
            page_from: from,
            page_to: to,
        }
    }

    #[test]
    fn citation_ok_matches_source_by_stem_case_insensitively() {
        let q = question();
        assert!(citation_ok(&q, &[cited("Stadtklima", Some(3), Some(3))]));
        assert!(!citation_ok(&q, &[cited("aufbewahrung", Some(3), Some(3))]));
    }

    #[test]
    fn citation_ok_requires_the_exact_page() {
        let q = question();
        assert!(citation_ok(&q, &[cited("stadtklima", Some(3), Some(3))]));
        assert!(!citation_ok(&q, &[cited("stadtklima", Some(1), Some(4))]));
        assert!(!citation_ok(&q, &[cited("stadtklima", Some(3), None)]));
        assert!(!citation_ok(&q, &[cited("stadtklima", None, None)]));
    }

    #[test]
    fn citation_page_in_range_accepts_a_covering_range() {
        let q = question();
        assert!(citation_page_in_range(
            &q,
            &[cited("stadtklima", Some(1), Some(4))]
        ));
        assert!(!citation_page_in_range(
            &q,
            &[cited("stadtklima", Some(4), Some(6))]
        ));
        assert!(citation_page_in_range(
            &q,
            &[cited("stadtklima", Some(3), None)]
        ));
        assert!(!citation_page_in_range(
            &q,
            &[cited("stadtklima", None, None)]
        ));
    }

    #[test]
    fn citation_ok_is_true_if_any_used_citation_matches() {
        let q = question();
        let used = vec![
            cited("aufbewahrung", Some(3), Some(3)),
            cited("stadtklima", Some(3), Some(3)),
        ];
        assert!(citation_ok(&q, &used));
    }

    #[test]
    fn answer_ok_requires_every_condition_and_allows_alternatives() {
        let q = question();
        assert!(answer_ok(&q, "Nach 14 Minuten, wie Santos zeigte."));
        assert!(answer_ok(&q, "vierzehn Minuten, siehe Santos."));
        assert!(!answer_ok(&q, "Nach 14 Minuten, ohne weitere Quelle."));
        assert!(!answer_ok(&q, "Santos allein reicht nicht."));
    }

    #[test]
    fn answer_ok_is_case_insensitive() {
        let q = question();
        assert!(answer_ok(&q, "NACH 14 MINUTEN, WIE SANTOS ZEIGTE."));
    }

    #[test]
    fn score_fails_when_the_turn_errored_even_with_matching_text() {
        let q = question();
        let result = score(
            &q,
            "14 Minuten, Santos",
            vec![cited("stadtklima", Some(3), Some(3))],
            vec!["S1".into()],
            0,
            0,
            10,
            Some("Zeitüberschreitung".into()),
        );
        assert!(!result.pass);
        assert!(!result.citation_ok);
        assert!(!result.answer_ok);
    }

    #[test]
    fn score_passes_when_both_checks_hold() {
        let q = question();
        let result = score(
            &q,
            "Nach 14 Minuten, wie Santos zeigte [S1].",
            vec![cited("stadtklima", Some(3), Some(3))],
            vec!["S1".into()],
            1,
            1,
            250,
            None,
        );
        assert!(result.pass);
    }

    #[test]
    fn summarize_counts_passes_out_of_the_total() {
        let q = question();
        let passing = score(
            &q,
            "14 Minuten, Santos",
            vec![cited("stadtklima", Some(3), Some(3))],
            vec!["S1".into()],
            0,
            0,
            1,
            None,
        );
        let failing = score(&q, "keine Ahnung", vec![], vec![], 0, 0, 1, None);
        let report = summarize(vec![passing, failing]);
        assert_eq!(report.total, 2);
        assert_eq!(report.passed, 1);
    }
}
