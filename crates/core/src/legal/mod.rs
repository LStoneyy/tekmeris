//! German federal laws from `gesetze-im-internet.de`: finding, importing,
//! citing and keeping them up to date as project sources.

pub mod alias;
pub mod cache;
pub mod cases;
pub mod import;
pub mod parse;
pub mod provider;
pub mod refresh;
pub mod types;

pub use alias::search_index;
pub use cache::{default_index_cache_path, load_or_refresh_index, DEFAULT_MAX_AGE};
pub use cases::{
    store_case_document, CaseDocument, CaseHit, CaseLawError, CaseLawProvider,
    OpenLegalDataProvider,
};
pub use import::{find_law_source, import_law, law_meta, ImportLawError, LawMeta};
pub use parse::{parse_law_xml, ParseError};
pub use provider::{FetchLawError, GiiLawProvider, IndexError, LawProvider};
pub use refresh::{
    refresh_due_laws, refresh_one, spawn_periodic_refresh, RefreshLawError, RefreshSummary,
    DEFAULT_REFRESH_INTERVAL, DEFAULT_REFRESH_MAX_AGE,
};
pub use types::{LawDocument, LawIndexEntry, Norm, NormParagraph};
