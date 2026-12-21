//! Project bibliography: a formatted reference list and a `.bib` export
//! built from whichever project sources carry bibliographic data.

pub mod bibtex;
pub mod entries;
pub mod format;

pub use bibtex::to_bibtex;
pub use entries::{build_bib_sources, BibAuthor, BibKind, BibSource};
pub use format::{format_bibliography, BibEntry, BibError};
