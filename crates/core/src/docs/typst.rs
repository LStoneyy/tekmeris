//! Compiles Typst sources to PDF + per-page SVG previews, as a library
//! (no subprocess, no network, no file-system font scanning): fonts come
//! from `typst-assets`' embedded set, and the only files a source can
//! read are the extra in-memory `files` passed in alongside it.

use std::time::Duration;

use async_trait::async_trait;
use typst_as_lib::TypstEngine;
use typst_layout::PagedDocument;

/// Hard ceiling on a Typst source's size.
pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;
/// Hard ceiling on a compiled document's page count.
pub const MAX_PAGES: usize = 200;
/// Hard ceiling on the rendered PDF's size.
pub const MAX_PDF_BYTES: usize = 50 * 1024 * 1024;
/// How long a single compile may run before it is treated as failed.
///
/// `spawn_blocking` cannot cancel the underlying OS thread once started,
/// so on timeout the compile keeps running to completion on its own
/// thread - wasting that thread's CPU time until it finishes - while the
/// caller already gets `RenderError::Timeout` back. This is a deliberate
/// trade-off: Typst compiles are normally well under this limit, and an
/// unbounded wait would be worse than an occasional abandoned thread.
const COMPILE_TIMEOUT: Duration = Duration::from_secs(30);

/// A compiled Typst document: the PDF plus one SVG string per page (in
/// order, 1-based page numbers map to `svg_pages[page - 1]`).
#[derive(Debug, Clone)]
pub struct TypstOutput {
    pub pdf: Vec<u8>,
    pub svg_pages: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    /// Compilation failed; `0` is a human-readable report, including file
    /// and line/column locations where Typst could resolve them.
    #[error("Typst-Fehler: {0}")]
    Compile(String),
    #[error("Rendern hat das Zeitlimit überschritten")]
    Timeout,
    #[error("Dokument überschreitet ein Größenlimit (Quelltext, Seitenzahl oder PDF)")]
    TooLarge,
}

/// Renders a Typst source (plus any extra files it may reference, e.g. a
/// `.bib` file for `#bibliography(...)`) to PDF and SVG previews.
/// Pluggable so other document kinds can get their own implementation
/// later without changing callers.
#[async_trait]
pub trait TypstRenderer: Send + Sync {
    async fn render(
        &self,
        source: &str,
        files: &[(String, Vec<u8>)],
    ) -> Result<TypstOutput, RenderError>;
}

/// The real implementation, using `typst-as-lib` with Typst's bundled
/// embedded fonts (`typst-assets`, feature `fonts`) - plain
/// `include_bytes!` data baked into the binary, not `typst-kit`'s font
/// search: that would also pull in system font scanning (`fontdb`),
/// which this must avoid.
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalTypstRenderer;

#[async_trait]
impl TypstRenderer for LocalTypstRenderer {
    async fn render(
        &self,
        source: &str,
        files: &[(String, Vec<u8>)],
    ) -> Result<TypstOutput, RenderError> {
        if source.len() > MAX_SOURCE_BYTES {
            return Err(RenderError::TooLarge);
        }

        let source = source.to_string();
        let files = files.to_vec();
        let task = tokio::task::spawn_blocking(move || compile_blocking(&source, &files));

        match tokio::time::timeout(COMPILE_TIMEOUT, task).await {
            Err(_elapsed) => Err(RenderError::Timeout),
            Ok(Err(_join_error)) => Err(RenderError::Compile(
                "interner Fehler beim Rendern".to_string(),
            )),
            Ok(Ok(result)) => result,
        }
    }
}

/// The actual (synchronous, CPU-bound) compile step, run inside
/// `spawn_blocking` by [`LocalTypstRenderer::render`].
fn compile_blocking(source: &str, files: &[(String, Vec<u8>)]) -> Result<TypstOutput, RenderError> {
    let mut builder = TypstEngine::builder()
        .main_file(("main.typ", source))
        .fonts(typst_assets::fonts());
    if !files.is_empty() {
        let binaries: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        builder = builder.with_static_file_resolver(binaries);
    }
    let engine = builder.build();

    let warned = engine.compile::<PagedDocument>();
    let doc = warned
        .output
        .map_err(|err| RenderError::Compile(err.to_string()))?;

    if doc.pages().len() > MAX_PAGES {
        return Err(RenderError::TooLarge);
    }

    let pdf_options = typst_pdf::PdfOptions::default();
    let pdf = typst_pdf::pdf(&doc, &pdf_options).map_err(|diags| {
        let message = diags
            .iter()
            .map(|d| d.message.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        RenderError::Compile(message)
    })?;
    if pdf.len() > MAX_PDF_BYTES {
        return Err(RenderError::TooLarge);
    }

    let svg_options = typst_svg::SvgOptions::default();
    let svg_pages = doc
        .pages()
        .iter()
        .map(|page| typst_svg::svg(page, &svg_options))
        .collect();

    Ok(TypstOutput { pdf, svg_pages })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn renders_a_minimal_document_to_one_pdf_and_one_svg_page() {
        let renderer = LocalTypstRenderer;
        let output = renderer
            .render("= Überschrift\nEin kurzer Absatz.", &[])
            .await
            .expect("render should succeed");

        assert!(output.pdf.starts_with(b"%PDF"));
        assert_eq!(output.svg_pages.len(), 1);
        assert!(output.svg_pages[0].contains("<svg"));
    }

    #[tokio::test]
    async fn a_syntax_error_reports_a_line_number() {
        let renderer = LocalTypstRenderer;
        let err = renderer
            .render("#let x = (", &[])
            .await
            .expect_err("malformed source must fail to compile");

        assert!(matches!(err, RenderError::Compile(_)));
        let message = err.to_string();
        assert!(message.starts_with("Typst-Fehler: "));
        // `SourceDiagnostics`'s `Display` appends "(at main.typ:<line>:<col>)".
        assert!(message.contains("main.typ:1"), "message was: {message}");
    }

    #[tokio::test]
    async fn a_source_can_cite_from_an_extra_bib_file() {
        let renderer = LocalTypstRenderer;
        let bib = b"@article{doe2020,\n  author = {Doe, Jane},\n  title = {A Title},\n  year = {2020},\n  journal = {J},\n}\n".to_vec();
        let source = "#bibliography(\"refs.bib\")\nSee @doe2020.";

        let output = renderer
            .render(source, &[("refs.bib".to_string(), bib)])
            .await
            .expect("render with a bibliography should succeed");

        assert!(output.pdf.starts_with(b"%PDF"));
        assert_eq!(output.svg_pages.len(), 1);
    }

    #[tokio::test]
    async fn oversized_source_is_rejected_before_compiling() {
        let renderer = LocalTypstRenderer;
        let huge = "a".repeat(MAX_SOURCE_BYTES + 1);
        let err = renderer
            .render(&huge, &[])
            .await
            .expect_err("source over the size limit must fail");
        assert!(matches!(err, RenderError::TooLarge));
    }
}
