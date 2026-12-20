//! A PDF's chunks must each sit on exactly one page, so a citation that
//! points at one always names a single page instead of a range.

use std::path::PathBuf;

use tekmeris_core::sources::chunking::{chunk_document, ChunkOptions};
use tekmeris_core::sources::ingest::{DocumentIngestor, SourceKind};
use tekmeris_core::sources::FallbackIngestor;

/// Finds `eval/pdfs/<name>` next to the workspace root regardless of the
/// test binary's working directory.
fn eval_pdf(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("eval")
        .join("pdfs")
        .join(name)
}

#[tokio::test]
async fn every_chunk_of_a_pdf_sits_on_exactly_one_page() {
    let path = eval_pdf("stadtklima.pdf");
    assert!(
        path.exists(),
        "fixture missing: {path:?} (run `tekmeris-eval generate` first)"
    );

    let doc = FallbackIngestor
        .extract(&path, SourceKind::Pdf)
        .await
        .expect("extract stadtklima.pdf");

    let drafts = chunk_document(&doc, ChunkOptions::default());
    assert!(!drafts.is_empty());

    for draft in &drafts {
        assert!(
            draft.page_from.is_some(),
            "PDF chunk without a page: {:?}",
            draft.text
        );
        assert_eq!(
            draft.page_from, draft.page_to,
            "chunk spans pages {:?}..{:?}: {:?}",
            draft.page_from, draft.page_to, draft.text
        );
    }
}
