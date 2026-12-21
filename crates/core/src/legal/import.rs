//! Imports a parsed [`LawDocument`] into a project as a `law` source: one
//! source per law and project, one chunk per Absatz.

use serde_json::json;

use crate::db::sources::{self, SourcePatch, SourceRecord};
use crate::db::{now_rfc3339, DbError};
use crate::sources::chunking::{split_overlong, ChunkDraft, ChunkOptions};
use crate::state::AppState;

use super::types::LawDocument;

#[derive(Debug, thiserror::Error)]
pub enum ImportLawError {
    #[error("Datenbankfehler: {0}")]
    Db(#[from] DbError),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
}

/// The Absatz-level location used both as the chunk's `section` (plain,
/// e.g. `"§ 19 Abs. 1"`) and, prefixed with the abbreviation and heading,
/// as the first line of its chunk text.
fn section_label(designation: &str, number: Option<&str>, single_unnumbered: bool) -> String {
    match number {
        Some(n) if !single_unnumbered => format!("{designation} Abs. {n}"),
        _ => designation.to_string(),
    }
}

fn header_line(abbreviation: &str, section: &str, heading: Option<&str>) -> String {
    match heading {
        Some(h) if !h.is_empty() => format!("{abbreviation} {section} – {h}"),
        _ => format!("{abbreviation} {section}"),
    }
}

fn token_count(text: &str) -> i64 {
    ((text.chars().count() as f64) / 4.0).ceil() as i64
}

/// Builds one chunk draft per Absatz (more than one when an Absatz is
/// longer than `opts.max_chars`: the header line stays with the first
/// piece only, every piece keeps the same `section`).
pub(crate) fn build_chunk_drafts(doc: &LawDocument, opts: ChunkOptions) -> Vec<ChunkDraft> {
    let mut drafts = Vec::new();
    for norm in &doc.norms {
        let single_unnumbered = norm.paragraphs.len() == 1 && norm.paragraphs[0].number.is_none();
        for paragraph in &norm.paragraphs {
            let section = section_label(
                &norm.designation,
                paragraph.number.as_deref(),
                single_unnumbered,
            );
            let header = header_line(&doc.abbreviation, &section, norm.heading.as_deref());
            let pieces = split_overlong(&paragraph.text, opts.max_chars);
            for (i, piece) in pieces.iter().enumerate() {
                let text = if i == 0 {
                    format!("{header}\n\n{piece}")
                } else {
                    piece.clone()
                };
                drafts.push(ChunkDraft {
                    ordinal: drafts.len() as i64,
                    token_count: token_count(&text),
                    page_from: None,
                    page_to: None,
                    section: Some(section.clone()),
                    text,
                });
            }
        }
    }
    drafts
}

#[derive(Debug, serde::Serialize, serde::Deserialize, Default)]
pub struct LawMeta {
    pub slug: String,
    pub abbreviation: String,
    pub build_date: String,
    pub status_note: Option<String>,
    pub checked_at: String,
}

/// Reads a source's `law` metadata, if it has any (i.e. it is a `law`
/// source created by this module).
pub fn law_meta(source: &SourceRecord) -> Option<LawMeta> {
    let meta = source.meta.as_deref()?;
    let value: serde_json::Value = serde_json::from_str(meta).ok()?;
    let law = value.get("law")?;
    serde_json::from_value(law.clone()).ok()
}

fn meta_json(meta: &LawMeta) -> Result<String, serde_json::Error> {
    serde_json::to_string(&json!({ "law": meta }))
}

/// Finds the `law` source already imported for `slug` in `project_id`,
/// if any.
pub async fn find_law_source(
    pool: &sqlx::SqlitePool,
    project_id: &str,
    slug: &str,
) -> Result<Option<SourceRecord>, DbError> {
    let sources = sources::list_for_project(pool, project_id).await?;
    Ok(sources
        .into_iter()
        .find(|s| s.kind == "law" && law_meta(s).is_some_and(|m| m.slug == slug)))
}

/// Imports `doc` into `project_id`: creates the `law` source (or reuses
/// the existing one for the same slug), replaces its chunks and hands
/// them to the indexer. Returns the number of norms and Absätze imported
/// alongside the stored source.
pub async fn import_law(
    state: &AppState,
    project_id: &str,
    doc: &LawDocument,
) -> Result<(SourceRecord, usize, usize), ImportLawError> {
    let existing = find_law_source(&state.pool, project_id, &doc.slug).await?;

    let title = format!("{} – {}", doc.abbreviation, doc.title);
    let meta = LawMeta {
        slug: doc.slug.clone(),
        abbreviation: doc.abbreviation.clone(),
        build_date: doc.build_date.clone(),
        status_note: doc.status_note.clone(),
        checked_at: now_rfc3339(),
    };

    let record = match existing {
        Some(record) => {
            sources::update(
                &state.pool,
                &record.id,
                SourcePatch {
                    title: Some(title),
                    ..Default::default()
                },
            )
            .await?
        }
        None => {
            let created = sources::create(&state.pool, project_id, "law", &title, None).await?;
            let url = format!("https://www.gesetze-im-internet.de/{}/", doc.slug);
            sources::update(
                &state.pool,
                &created.id,
                sources::SourcePatch {
                    url: Some(Some(url)),
                    ..Default::default()
                },
            )
            .await?
        }
    };
    sources::set_meta(&state.pool, &record.id, &meta_json(&meta)?).await?;
    sources::set_status(&state.pool, &record.id, "processing", None).await?;

    let drafts = build_chunk_drafts(doc, ChunkOptions::default());
    let norm_count = doc.norms.len();
    let absatz_count = doc.norms.iter().map(|n| n.paragraphs.len()).sum();
    sources::replace_chunks(&state.pool, &record.id, &drafts).await?;

    if let Err(err) = state.indexer.index_source(&state.pool, &record.id).await {
        tracing::warn!(error = %err, source_id = %record.id, "chunk indexer failed for law source");
    }

    sources::set_status(&state.pool, &record.id, "ready", None).await?;
    let record = sources::get(&state.pool, &record.id).await?;
    Ok((record, norm_count, absatz_count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::legal::types::{LawDocument, Norm, NormParagraph};

    fn doc() -> LawDocument {
        LawDocument {
            slug: "ustg_1980".into(),
            abbreviation: "UStG".into(),
            title: "Umsatzsteuergesetz".into(),
            build_date: "1".into(),
            status_note: None,
            norms: vec![Norm {
                designation: "§ 19".into(),
                heading: Some("Besteuerung der Kleinunternehmer".into()),
                paragraphs: vec![
                    NormParagraph {
                        number: Some("1".into()),
                        text: "(1) Ein Text.".into(),
                    },
                    NormParagraph {
                        number: Some("2".into()),
                        text: "(2) Noch ein Text.".into(),
                    },
                ],
            }],
        }
    }

    #[test]
    fn builds_one_chunk_per_absatz_with_section_and_header() {
        let drafts = build_chunk_drafts(&doc(), ChunkOptions::default());
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[0].section.as_deref(), Some("§ 19 Abs. 1"));
        assert!(drafts[0]
            .text
            .starts_with("UStG § 19 Abs. 1 – Besteuerung der Kleinunternehmer\n\n(1) Ein Text."));
        assert_eq!(drafts[1].section.as_deref(), Some("§ 19 Abs. 2"));
    }

    #[test]
    fn single_unnumbered_absatz_uses_the_bare_designation() {
        let mut doc = doc();
        doc.norms[0].paragraphs = vec![NormParagraph {
            number: None,
            text: "Text ohne Nummer.".into(),
        }];
        let drafts = build_chunk_drafts(&doc, ChunkOptions::default());
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].section.as_deref(), Some("§ 19"));
    }

    #[test]
    fn an_overlong_absatz_is_split_but_keeps_its_section_on_every_piece() {
        let mut doc = doc();
        let long_text = std::iter::repeat_n("Ein langer Satz hier. ", 200).collect::<String>();
        doc.norms[0].paragraphs = vec![NormParagraph {
            number: Some("1".into()),
            text: long_text,
        }];
        let opts = ChunkOptions::default();
        let drafts = build_chunk_drafts(&doc, opts);
        assert!(drafts.len() > 1, "expected the Absatz to be split");
        for draft in &drafts {
            assert_eq!(draft.section.as_deref(), Some("§ 19 Abs. 1"));
        }
        assert!(drafts[0].text.starts_with("UStG § 19 Abs. 1"));
        assert!(!drafts[1].text.starts_with("UStG"));
    }
}
