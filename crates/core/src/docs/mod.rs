//! Documents as project assets: versioned, rendered files stored on disk
//! and tracked in the `assets`/`asset_versions` tables. Typst (in-process)
//! and LaTeX (via the external `tectonic`) are implemented; `service`/
//! `store` are kind-agnostic so slides and office formats can plug in
//! later.

pub mod latex;
pub mod process;
pub mod service;
pub mod store;
pub mod templates;
pub mod typst;
