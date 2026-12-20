use std::path::Path;

use async_trait::async_trait;

/// What kind of source a file was uploaded or registered as. Drives which
/// extraction path is used and is stored verbatim as `sources.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Pdf,
    Web,
    Zotero,
    Law,
    Decision,
    Note,
    Docx,
    Markdown,
    Text,
}

impl SourceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            SourceKind::Pdf => "pdf",
            SourceKind::Web => "web",
            SourceKind::Zotero => "zotero",
            SourceKind::Law => "law",
            SourceKind::Decision => "decision",
            SourceKind::Note => "note",
            SourceKind::Docx => "docx",
            SourceKind::Markdown => "markdown",
            SourceKind::Text => "text",
        }
    }

    /// Parses the `kind` string as stored in `sources.kind`.
    pub fn from_db_str(s: &str) -> Option<Self> {
        match s {
            "pdf" => Some(SourceKind::Pdf),
            "web" => Some(SourceKind::Web),
            "zotero" => Some(SourceKind::Zotero),
            "law" => Some(SourceKind::Law),
            "decision" => Some(SourceKind::Decision),
            "note" => Some(SourceKind::Note),
            "docx" => Some(SourceKind::Docx),
            "markdown" => Some(SourceKind::Markdown),
            "text" => Some(SourceKind::Text),
            _ => None,
        }
    }

    /// Detects a kind from a file extension (without the leading dot,
    /// case-insensitive). Only the kinds an upload can produce are
    /// recognised here; everything else is `None`.
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "pdf" => Some(SourceKind::Pdf),
            "docx" => Some(SourceKind::Docx),
            "md" | "markdown" => Some(SourceKind::Markdown),
            "txt" => Some(SourceKind::Text),
            _ => None,
        }
    }
}

/// One block of extracted text within a page: either a heading (with its
/// outline level) or a paragraph of body text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading { level: u8, text: String },
    Paragraph(String),
}

/// A single page's worth of extracted blocks. `page_no` is `None` for
/// formats without a native notion of pages (DOCX, Markdown, plain text).
#[derive(Debug, Clone, Default)]
pub struct ExtractedPage {
    pub page_no: Option<u32>,
    pub blocks: Vec<Block>,
}

/// The result of extracting a document's structure and text, independent
/// of which ingestor produced it.
#[derive(Debug, Clone, Default)]
pub struct ExtractedDocument {
    pub title: Option<String>,
    pub pages: Vec<ExtractedPage>,
    /// Set by `ChainIngestor` to record which underlying ingestor actually
    /// produced this document ("docling" or "fallback"), so the caller can
    /// stamp it into the source's `meta`. `None` when an ingestor is used
    /// directly, outside the chain.
    pub ingestor_used: Option<&'static str>,
}

#[derive(Debug, thiserror::Error)]
pub enum IngestError {
    #[error("unsupported source kind for this ingestor")]
    Unsupported,
    #[error("the document contained no extractable text")]
    NoText,
    #[error("failed to read file: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to reach the document conversion service: {0}")]
    Network(String),
    #[error("document conversion service returned an error: {0}")]
    Remote(String),
    #[error("failed to parse document: {0}")]
    Parse(String),
}

/// Extracts structured text from a document file. Implementations must be
/// object-safe so `AppState` can hold one behind an `Arc<dyn
/// DocumentIngestor>` and tests can swap it out.
#[async_trait]
pub trait DocumentIngestor: Send + Sync {
    async fn extract(
        &self,
        file: &Path,
        kind: SourceKind,
    ) -> Result<ExtractedDocument, IngestError>;
}
