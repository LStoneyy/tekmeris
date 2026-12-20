//! Library side of the evidence eval: renders the sample corpus to PDFs,
//! scores a run's answers against `eval/questions.json`, and drives the
//! actual chat pipeline for the `run` subcommand. Kept separate from
//! `main.rs` so the scoring logic and the PDF generation can be unit
//! tested without going through the CLI at all.

pub mod pdf;
pub mod runner;
pub mod scoring;
