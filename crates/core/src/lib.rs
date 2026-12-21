pub mod api;
pub mod bibliography;
pub mod config;
pub mod db;
pub mod error;
pub mod harness;
pub mod literature;
pub mod llm;
pub mod retrieval;
mod serve;
pub mod sources;
pub mod state;
pub mod tools;
pub mod web;
pub mod zotero;

pub use config::Config;
pub use serve::{build_state, serve};
pub use state::AppState;
