//! Documents as project assets: versioned, rendered files stored on disk
//! and tracked in the `assets`/`asset_versions` tables. Only the Typst
//! kind is implemented so far; `service`/`store` are kind-agnostic so
//! LaTeX, slides and office formats can plug in later.

pub mod service;
pub mod store;
pub mod typst;
