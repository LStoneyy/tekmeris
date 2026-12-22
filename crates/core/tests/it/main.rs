//! All of this crate's integration tests, merged into one binary so each
//! no longer links its own ~220 MB copy of the test harness and its
//! dependencies.

mod common;

mod agent_test;
mod api_test;
mod assets_test;
mod bibliography_test;
mod budget_test;
mod chat_sse_test;
mod chunking_pdf_test;
mod cors_test;
mod documents_tools_test;
mod invoice_recipe_test;
mod laws_test;
mod learning_test;
mod legal_cases_tools_test;
mod literature_test;
mod openai_compat_wiremock_test;
mod recipe_test;
mod search_test;
mod settings_embedding_sync_test;
mod slides_from_outline_test;
mod sources_test;
mod streaming_timeout_test;
mod thesis_scaffold_test;
mod tools_test;
mod web_test;
mod zotero_test;
