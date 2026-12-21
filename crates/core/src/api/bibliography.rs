use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::bibliography::{build_bib_sources, format_bibliography, to_bibtex, BibEntry};
use crate::db::projects;
use crate::db::sources as db_sources;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

const DEFAULT_STYLE: &str = "apa";
const DEFAULT_LOCALE: &str = "de-DE";

#[derive(Debug, Deserialize)]
pub struct BibliographyQuery {
    pub style: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct BibliographyResponse {
    pub style: String,
    pub entries: Vec<BibEntry>,
}

/// `GET /api/projects/{id}/bibliography?style=…`
pub async fn get(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Query(query): Query<BibliographyQuery>,
) -> ApiResult<Json<BibliographyResponse>> {
    let project = projects::get(&state.pool, &project_id).await?;
    let style = query
        .style
        .or(project.citation_style)
        .unwrap_or_else(|| DEFAULT_STYLE.to_string());

    let sources = db_sources::list_for_project(&state.pool, &project_id).await?;
    let bib_sources = build_bib_sources(&sources);
    let entries = format_bibliography(&bib_sources, &style, DEFAULT_LOCALE)
        .map_err(|e| ApiError::Internal(anyhow::anyhow!(e)))?;

    Ok(Json(BibliographyResponse { style, entries }))
}

/// `GET /api/projects/{id}/bibliography.bib`
pub async fn bibtex(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> ApiResult<Response> {
    let project = projects::get(&state.pool, &project_id).await?;
    let sources = db_sources::list_for_project(&state.pool, &project_id).await?;
    let bib_sources = build_bib_sources(&sources);
    let body = to_bibtex(&bib_sources);
    let filename = slugify(&project.name);

    Ok((
        [
            (
                header::CONTENT_TYPE,
                "text/x-bibtex; charset=utf-8".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}.bib\""),
            ),
        ],
        body,
    )
        .into_response())
}

/// Lower-case ASCII slug for the `.bib` download's file name: non
/// alphanumerics collapse to `-`, an empty result falls back to
/// "literatur".
fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_was_dash = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_was_dash = false;
        } else if !last_was_dash && !out.is_empty() {
            out.push('-');
            last_was_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "literatur".to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_lowercases_and_collapses_non_alphanumerics() {
        assert_eq!(
            slugify("Mein Projekt: Stadtklima!"),
            "mein-projekt-stadtklima"
        );
    }

    #[test]
    fn slugify_falls_back_to_literatur_for_an_empty_or_symbol_only_name() {
        assert_eq!(slugify(""), "literatur");
        assert_eq!(slugify("???"), "literatur");
    }
}
