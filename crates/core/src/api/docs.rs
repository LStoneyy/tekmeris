//! Diagnostics for the document-rendering backends: whether LaTeX
//! rendering (`tectonic`) and `.pptx` rendering (`officecli`) are
//! actually usable, so the frontend can explain an otherwise-opaque
//! "... ist nicht eingerichtet" failure upfront instead of only after a
//! failed attempt.

use axum::extract::State;
use axum::Json;
use serde::Serialize;

use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct DocsStatusResponse {
    pub latex_available: bool,
    pub office_available: bool,
}

pub async fn status(State(state): State<AppState>) -> Json<DocsStatusResponse> {
    Json(DocsStatusResponse {
        latex_available: state.latex.available(),
        office_available: state.office.available(),
    })
}
