//! Data types shared by the law provider, parser and storage layer.

use serde::{Deserialize, Serialize};

/// One entry of the gesetze-im-internet.de table of contents: a law's
/// slug (the path segment used for both `xml.zip` and the human-readable
/// pages) and its display title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LawIndexEntry {
    pub slug: String,
    pub title: String,
}

/// A parsed law: its metadata plus every norm (paragraph/article) that
/// carries actual text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LawDocument {
    pub slug: String,
    /// Short abbreviation (`amtabk`, falling back to the first `jurabk`
    /// when a law has no official short form).
    pub abbreviation: String,
    /// Full title (`langue`).
    pub title: String,
    /// The `builddate` attribute of the `<dokumente>` root, used to
    /// detect whether a law changed since it was last imported.
    pub build_date: String,
    /// The "Stand" comment (e.g. "zuletzt geändert durch …"), when present.
    pub status_note: Option<String>,
    pub norms: Vec<Norm>,
}

/// One paragraph or article (`§ 19`, `Art. 1`) with actual text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Norm {
    /// The designation as it appears in the source, e.g. `"§ 19"` or
    /// `"Art. 1"`.
    pub designation: String,
    pub heading: Option<String>,
    pub paragraphs: Vec<NormParagraph>,
}

/// One Absatz within a norm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormParagraph {
    /// The Absatz number, when the text starts with one (`"1"`, `"2a"`).
    /// `None` for a norm with a single, unnumbered Absatz.
    pub number: Option<String>,
    pub text: String,
}
