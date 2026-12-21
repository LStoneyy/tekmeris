//! Checks that the generated PDFs actually carry what the eval needs:
//! every page's text comes back intact (umlauts and ß included) through
//! the project's own fallback extractor, and every question's expected
//! fact really sits on the page `eval/questions.json` claims it does.

use std::path::{Path, PathBuf};

use tekmeris_core::sources::fallback::FallbackIngestor;
use tekmeris_core::sources::ingest::{Block, DocumentIngestor, SourceKind};
use tekmeris_eval::scoring::{self, ContainsCondition};

fn eval_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("eval")
}

async fn extract_pages(pdf_path: &Path) -> Vec<String> {
    let doc = FallbackIngestor
        .extract(pdf_path, SourceKind::Pdf)
        .await
        .unwrap_or_else(|e| panic!("could not extract {}: {e}", pdf_path.display()));
    doc.pages
        .into_iter()
        .map(|page| {
            page.blocks
                .into_iter()
                .map(|block| match block {
                    Block::Paragraph(text) => text,
                    Block::Heading { text, .. } => text,
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect()
}

#[tokio::test]
async fn generated_pdfs_round_trip_umlauts_and_page_numbers() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let pdfs_dir = tmp.path().to_path_buf();
    tekmeris_eval::pdf::generate_all(&eval_dir().join("corpus"), &pdfs_dir)
        .expect("generate the sample PDFs first");

    for name in ["stadtklima", "aufbewahrung", "gedaechtnis"] {
        let path = pdfs_dir.join(format!("{name}.pdf"));
        let pages = extract_pages(&path).await;
        assert!(
            pages.len() >= 5 && pages.len() <= 7,
            "{name}: expected 5-7 pages, got {}",
            pages.len()
        );
        let joined = pages.join("\n");
        for ch in ["ä", "ö", "ü", "ß"] {
            assert!(
                joined.contains(ch),
                "{name}: expected an umlaut/ß ({ch}) to survive the round trip"
            );
        }
        assert!(
            !joined.to_lowercase().contains("�"),
            "{name}: extraction produced replacement characters"
        );
    }
}

/// Collapses all whitespace runs (including the line breaks `pdf-extract`
/// inserts at its own discretion between what was one wrapped sentence
/// in the PDF) into single spaces, so a fact phrase matches regardless
/// of exactly where the renderer happened to end a line.
fn normalize_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[tokio::test]
async fn every_question_s_fact_sits_on_its_claimed_page_and_nowhere_else() {
    let eval_dir = eval_dir();
    let tmp = tempfile::tempdir().expect("create temp dir");
    let pdfs_dir = tmp.path().to_path_buf();
    tekmeris_eval::pdf::generate_all(&eval_dir.join("corpus"), &pdfs_dir)
        .expect("generate the sample PDFs first");

    let questions = scoring::load_questions(&eval_dir.join("questions.json")).unwrap();
    assert_eq!(questions.len(), 10, "expected exactly ten questions");

    let mut pages_by_source: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for name in ["stadtklima", "aufbewahrung", "gedaechtnis"] {
        let pages = extract_pages(&pdfs_dir.join(format!("{name}.pdf"))).await;
        pages_by_source.insert(format!("{name}.pdf"), pages);
    }

    for question in &questions {
        let pages = pages_by_source
            .get(&question.source)
            .unwrap_or_else(|| panic!("{}: unknown source {}", question.id, question.source));
        let page_index = (question.page - 1) as usize;
        let page_text = normalize_whitespace(
            pages
                .get(page_index)
                .unwrap_or_else(|| panic!("{}: page {} out of range", question.id, question.page)),
        )
        .to_lowercase();

        for condition in &question.answer_contains {
            let alternatives: Vec<&str> = match condition {
                ContainsCondition::One(s) => vec![s.as_str()],
                ContainsCondition::AnyOf(list) => list.iter().map(|s| s.as_str()).collect(),
            };
            let found_on_claimed_page = alternatives
                .iter()
                .any(|needle| page_text.contains(&needle.to_lowercase()));
            assert!(
                found_on_claimed_page,
                "{}: none of {:?} found on page {} of {}",
                question.id, alternatives, question.page, question.source
            );

            // Uniqueness: the same fact should not also appear on a
            // different page of the same document, so the expected page
            // is unambiguous.
            for (other_index, other_text) in pages.iter().enumerate() {
                if other_index == page_index {
                    continue;
                }
                let other_lower = normalize_whitespace(other_text).to_lowercase();
                let also_on_other_page = alternatives
                    .iter()
                    .any(|needle| other_lower.contains(&needle.to_lowercase()));
                assert!(
                    !also_on_other_page,
                    "{}: {:?} also found on page {} of {}, expected only page {}",
                    question.id,
                    alternatives,
                    other_index + 1,
                    question.source,
                    question.page
                );
            }
        }
    }
}

/// `generate_all` is deterministic, so regenerating the sample PDFs into
/// a fresh temp dir must produce exactly what's already committed under
/// `eval/pdfs`. Every other test in this file (and in `pipeline_test.rs`)
/// relies on that to read the committed PDFs safely without the two ever
/// racing to rewrite them.
#[tokio::test]
async fn generating_into_a_temp_dir_matches_the_committed_pdfs_byte_for_byte() {
    let eval_dir = eval_dir();
    let tmp = tempfile::tempdir().expect("create temp dir");
    let pdfs_dir = tmp.path().to_path_buf();
    tekmeris_eval::pdf::generate_all(&eval_dir.join("corpus"), &pdfs_dir)
        .expect("generate the sample PDFs first");

    for name in ["stadtklima", "aufbewahrung", "gedaechtnis"] {
        let generated = std::fs::read(pdfs_dir.join(format!("{name}.pdf")))
            .unwrap_or_else(|e| panic!("could not read generated {name}.pdf: {e}"));
        let committed = std::fs::read(eval_dir.join("pdfs").join(format!("{name}.pdf")))
            .unwrap_or_else(|e| panic!("could not read committed {name}.pdf: {e}"));
        assert_eq!(
            generated, committed,
            "{name}.pdf: freshly generated bytes differ from the committed file"
        );
    }
}
