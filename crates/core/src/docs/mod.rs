//! Documents as project assets: versioned, rendered files stored on disk
//! and tracked in the `assets`/`asset_versions` tables. Typst (in-process),
//! LaTeX (via the external `tectonic`) and slide decks (Beamer through the
//! LaTeX path, or `.pptx` via the external `officecli`, see `office`) are
//! implemented; `service`/`store` are kind-agnostic.

pub mod latex;
pub mod office;
pub mod outline;
pub mod process;
pub mod service;
pub mod store;
pub mod templates;
pub mod typst;
