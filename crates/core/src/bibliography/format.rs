//! Formats a project's bibliography as a reference list using
//! `hayagriva`'s bundled CSL styles and locales — no network access, no
//! extra data files beyond what the crate ships.
//!
//! `style` is the project's `citation_style` value. Not every value maps
//! to a style hayagriva bundles; where it doesn't, the closest bundled
//! style is used instead:
//!
//! | project `citation_style`   | hayagriva/CSL style            | note                                                      |
//! |-----------------------------|---------------------------------|-----------------------------------------------------------|
//! | `apa`                       | `apa` (APA 7th edition)          | exact match                                                |
//! | `chicago-author-date`       | `chicago-author-date`            | exact match                                                |
//! | `ieee`                      | `ieee`                           | exact match                                                |
//! | `harvard-cite-them-right`   | `harvard-cite-them-right`        | exact match                                                |
//! | `din-1505-2`                | `deutsche-sprache`               | DIN 1505-2 isn't bundled; "Deutsche Sprache" is the closest bundled alphabetical German academic style |
//! | anything else / unset       | `apa`                            | fallback                                                   |

use std::collections::HashMap;

use hayagriva::archive::{self, ArchivedStyle};
use hayagriva::citationberg::{FontStyle, LocaleCode, Style};
use hayagriva::{
    io, BibliographyDriver, BibliographyRequest, BufWriteFormat, CitationItem, CitationRequest,
    ElemChild, ElemChildren,
};
use serde::{Deserialize, Serialize};

use super::bibtex::entry_to_bibtex;
use super::entries::BibSource;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BibEntry {
    pub source_id: String,
    pub citekey: String,
    pub text: String,
    pub html: String,
}

#[derive(Debug, thiserror::Error)]
pub enum BibError {
    #[error("Literaturangaben konnten nicht gelesen werden: {0}")]
    Parse(String),
    #[error("Zitationsstil konnte nicht geladen werden")]
    UnsupportedStyle,
}

fn map_style(style: &str) -> ArchivedStyle {
    match style {
        "apa" => ArchivedStyle::AmericanPsychologicalAssociation,
        "chicago-author-date" => ArchivedStyle::ChicagoAuthorDate,
        "ieee" => ArchivedStyle::InstituteOfElectricalAndElectronicsEngineers,
        "harvard-cite-them-right" => ArchivedStyle::HarvardCiteThemRight,
        "din-1505-2" => ArchivedStyle::DeutscheSprache,
        _ => ArchivedStyle::AmericanPsychologicalAssociation,
    }
}

/// Formats `sources` in `style` (a `citation_style` value, see the
/// mapping table above) and `locale` (a BCP-47 tag like `de-DE`).
pub fn format_bibliography(
    sources: &[BibSource],
    style: &str,
    locale: &str,
) -> Result<Vec<BibEntry>, BibError> {
    if sources.is_empty() {
        return Ok(Vec::new());
    }

    let bibtex = sources
        .iter()
        .map(entry_to_bibtex)
        .collect::<Vec<_>>()
        .join("\n");
    let library =
        io::from_biblatex_str(&bibtex).map_err(|errs| BibError::Parse(format!("{errs:?}")))?;

    let Style::Independent(csl_style) = map_style(style).get() else {
        return Err(BibError::UnsupportedStyle);
    };

    let locales = archive::locales();
    let locale_code = LocaleCode(locale.to_string());

    let mut driver = BibliographyDriver::new();
    for entry in library.iter() {
        driver.citation(CitationRequest::from_items(
            vec![CitationItem::with_entry(entry)],
            &csl_style,
            &locales,
        ));
    }

    let finished = driver.finish(BibliographyRequest {
        style: &csl_style,
        locale: Some(locale_code),
        locale_files: &locales,
    });

    let Some(bibliography) = finished.bibliography else {
        return Err(BibError::UnsupportedStyle);
    };

    let by_key: HashMap<&str, &BibSource> =
        sources.iter().map(|s| (s.citekey.as_str(), s)).collect();

    let mut out = Vec::new();
    for item in &bibliography.items {
        let Some(source) = by_key.get(item.key.as_str()) else {
            continue;
        };
        let mut text = String::new();
        item.content
            .write_buf(&mut text, BufWriteFormat::Plain)
            .map_err(|e| BibError::Parse(e.to_string()))?;
        let mut html = String::new();
        render_html(&item.content, &mut html);
        out.push(BibEntry {
            source_id: source.source_id.clone(),
            citekey: item.key.clone(),
            text,
            html,
        });
    }
    Ok(out)
}

/// Renders `children` to HTML: italic runs become `<i>…</i>`, everything
/// else is plain, HTML-escaped text. hayagriva's own `Html` writer emits
/// `<span style="...">` for every formatting attribute, which is more
/// than the API is meant to expose, so this walks the element tree
/// itself instead of using `ElemChildren::write_buf`.
fn render_html(children: &ElemChildren, out: &mut String) {
    for child in &children.0 {
        match child {
            ElemChild::Text(text) => push_run(out, &text.text, text.formatting.font_style),
            ElemChild::Elem(elem) => render_html(&elem.children, out),
            ElemChild::Markup(markup) => out.push_str(&html_escape(markup)),
            ElemChild::Link { text, .. } => push_run(out, &text.text, text.formatting.font_style),
            ElemChild::Transparent { .. } => {}
        }
    }
}

fn push_run(out: &mut String, text: &str, font_style: FontStyle) {
    let italic = font_style == FontStyle::Italic;
    if italic {
        out.push_str("<i>");
    }
    out.push_str(&html_escape(text));
    if italic {
        out.push_str("</i>");
    }
}

fn html_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bibliography::entries::{BibAuthor, BibKind};

    fn article_with_two_authors() -> BibSource {
        BibSource {
            source_id: "s1".to_string(),
            citekey: "schmidtweber2020klima".to_string(),
            kind: BibKind::Article,
            title: "Das Klima der Stadt".to_string(),
            authors: vec![
                BibAuthor {
                    family: Some("Schmidt".to_string()),
                    given: Some("Anna".to_string()),
                },
                BibAuthor {
                    family: Some("Weber".to_string()),
                    given: Some("Jan".to_string()),
                },
            ],
            year: Some(2020),
            venue: Some("Zeitschrift für Geographie".to_string()),
            volume: Some("12".to_string()),
            issue: Some("3".to_string()),
            pages: Some("100-110".to_string()),
            publisher: None,
            doi: Some("10.1/xyz".to_string()),
            url: None,
        }
    }

    #[test]
    fn apa_entry_has_authors_year_title_and_italic_venue() {
        let entries = format_bibliography(&[article_with_two_authors()], "apa", "de-DE").unwrap();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert!(entry.text.contains("Schmidt"), "text was: {}", entry.text);
        assert!(entry.text.contains("Weber"), "text was: {}", entry.text);
        assert!(entry.text.contains("(2020)"), "text was: {}", entry.text);
        assert!(
            entry.text.contains("Das Klima der Stadt"),
            "text was: {}",
            entry.text
        );
        assert!(
            entry.html.contains("<i>Zeitschrift für Geographie</i>"),
            "html was: {}",
            entry.html
        );
        assert!(entry.text.contains("10.1/xyz"), "text was: {}", entry.text);
    }

    #[test]
    fn ieee_entry_is_available_and_numbered_or_ordered_by_citekey() {
        let entries = format_bibliography(&[article_with_two_authors()], "ieee", "de-DE").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].citekey, "schmidtweber2020klima");
        assert!(
            !entries[0].text.is_empty(),
            "ieee should still produce bibliography text"
        );
    }

    #[test]
    fn unknown_style_falls_back_to_apa() {
        let apa = format_bibliography(&[article_with_two_authors()], "apa", "de-DE").unwrap();
        let fallback =
            format_bibliography(&[article_with_two_authors()], "does-not-exist", "de-DE").unwrap();
        assert_eq!(apa[0].text, fallback[0].text);
    }

    #[test]
    fn empty_source_list_yields_an_empty_bibliography() {
        let entries = format_bibliography(&[], "apa", "de-DE").unwrap();
        assert!(entries.is_empty());
    }

    /// Regression test for a real-world record whose `LitKind` came back
    /// as `Other` (an unrecognised provider "type"): before the
    /// `BibKind::Other` → `misc` mapping in `bibtex::entry_to_bibtex` was
    /// changed to `article`, hayagriva's APA style both dropped the
    /// known venue and left a stray comma after the year, e.g.
    /// `Schmidt, A., & Weber, J. (2020,). Das Klima der Stadt.`.
    #[test]
    fn other_kind_with_a_known_venue_gets_a_clean_year_and_keeps_the_venue() {
        let mut source = article_with_two_authors();
        source.kind = BibKind::Other;
        source.volume = None;
        source.issue = None;
        source.pages = None;
        let entries = format_bibliography(&[source], "apa", "de-DE").unwrap();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert!(entry.text.contains("(2020)."), "text was: {}", entry.text);
        assert!(
            !entry.text.contains("(2020,)"),
            "stray comma after year: {}",
            entry.text
        );
        assert!(
            entry.html.contains("<i>Zeitschrift für Geographie</i>"),
            "html was: {}",
            entry.html
        );
    }

    #[test]
    fn other_kind_without_a_venue_still_gets_a_clean_year() {
        let mut source = article_with_two_authors();
        source.kind = BibKind::Other;
        source.venue = None;
        source.volume = None;
        source.issue = None;
        source.pages = None;
        let entries = format_bibliography(&[source], "apa", "de-DE").unwrap();
        assert_eq!(entries.len(), 1);
        assert!(
            entries[0].text.contains("(2020)."),
            "text was: {}",
            entries[0].text
        );
    }
}
