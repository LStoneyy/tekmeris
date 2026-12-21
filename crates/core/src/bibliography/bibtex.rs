//! Renders [`BibSource`]s as a `.bib` file. Also the seam
//! `format::format_bibliography` uses to hand entries to `hayagriva`: one
//! BibLaTeX string both the download route and the formatter can parse.

use super::entries::{BibKind, BibSource};

/// One BibLaTeX record for `source`, including the trailing blank line.
pub fn entry_to_bibtex(source: &BibSource) -> String {
    // `BibKind::Other` is used whenever the source's own kind or a
    // provider's "type" field couldn't be mapped to anything more
    // specific; most such records are still ordinary articles with a
    // year, authors and (often) a venue. BibLaTeX's generic `misc` type
    // doesn't declare a `journal` field, so hayagriva silently drops it
    // -- and separately, its bundled APA style renders `misc`'s date
    // with a stray trailing comma, e.g. "(2020,)." instead of "(2020).".
    // `article` is the closest well-supported type and renders cleanly
    // whether or not a venue is present, so it's used for `Other` too.
    let entry_type = match source.kind {
        BibKind::Article | BibKind::Preprint | BibKind::Other => "article",
        BibKind::Book => "book",
        BibKind::Chapter => "incollection",
        BibKind::Thesis => "phdthesis",
        BibKind::Report => "techreport",
        BibKind::Web => "online",
    };

    let mut fields: Vec<(&str, String)> = Vec::new();

    let author_field = authors_field(source);
    if !author_field.is_empty() {
        fields.push(("author", author_field));
    }
    fields.push(("title", format!("{{{}}}", escape(&source.title))));
    if let Some(year) = source.year {
        fields.push(("year", year.to_string()));
    }
    if let Some(venue) = &source.venue {
        let field_name = match source.kind {
            BibKind::Chapter => "booktitle",
            _ => "journal",
        };
        fields.push((field_name, escape(venue)));
    }
    if let Some(volume) = &source.volume {
        fields.push(("volume", escape(volume)));
    }
    if let Some(issue) = &source.issue {
        fields.push(("number", escape(issue)));
    }
    if let Some(pages) = &source.pages {
        fields.push(("pages", escape_pages(pages)));
    }
    if let Some(publisher) = &source.publisher {
        fields.push(("publisher", escape(publisher)));
    }
    if let Some(doi) = &source.doi {
        fields.push(("doi", escape(doi)));
    }
    if let Some(url) = &source.url {
        fields.push(("url", escape(url)));
    }

    let body = fields
        .iter()
        .map(|(k, v)| format!("  {k} = {{{v}}}"))
        .collect::<Vec<_>>()
        .join(",\n");

    format!("@{entry_type}{{{},\n{body}\n}}\n", source.citekey)
}

/// `Family, Given and Family, Given and …`.
fn authors_field(source: &BibSource) -> String {
    source
        .authors
        .iter()
        .map(|a| match (&a.family, &a.given) {
            (Some(family), Some(given)) => format!("{}, {}", escape(family), escape(given)),
            (Some(family), None) => escape(family),
            (None, Some(given)) => escape(given),
            (None, None) => String::new(),
        })
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" and ")
}

fn escape_pages(raw: &str) -> String {
    escape(raw).replace('-', "--").replace("––", "--")
}

/// Escapes LaTeX special characters. Umlauts and other non-ASCII text
/// stay as UTF-8 (BibTeX readers handle that fine these days).
fn escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '&' | '%' | '$' | '#' | '_' | '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            '~' => out.push_str("\\textasciitilde{}"),
            '^' => out.push_str("\\textasciicircum{}"),
            '\\' => out.push_str("\\textbackslash{}"),
            other => out.push(other),
        }
    }
    out
}

/// Renders the whole `.bib` file: one entry per source, sorted by
/// citekey, separated by a blank line.
pub fn to_bibtex(sources: &[BibSource]) -> String {
    let mut ordered: Vec<&BibSource> = sources.iter().collect();
    ordered.sort_by(|a, b| a.citekey.cmp(&b.citekey));
    ordered
        .iter()
        .map(|s| entry_to_bibtex(s))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bibliography::entries::BibAuthor;

    fn article() -> BibSource {
        BibSource {
            source_id: "s1".to_string(),
            citekey: "schmidt2020klima".to_string(),
            kind: BibKind::Article,
            title: "Das Klima & die Stadt".to_string(),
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

    fn book() -> BibSource {
        BibSource {
            source_id: "s2".to_string(),
            citekey: "weiss1999buch".to_string(),
            kind: BibKind::Book,
            title: "Ein Buch".to_string(),
            authors: vec![BibAuthor {
                family: Some("Weiß".to_string()),
                given: Some("Jan".to_string()),
            }],
            year: Some(1999),
            venue: None,
            volume: None,
            issue: None,
            pages: None,
            publisher: Some("Großverlag".to_string()),
            doi: None,
            url: None,
        }
    }

    fn web() -> BibSource {
        BibSource {
            source_id: "s3".to_string(),
            citekey: "stadt2021seite".to_string(),
            kind: BibKind::Web,
            title: "Eine Webseite".to_string(),
            authors: vec![],
            year: Some(2021),
            venue: None,
            volume: None,
            issue: None,
            pages: None,
            publisher: None,
            doi: None,
            url: Some("https://example.org/seite".to_string()),
        }
    }

    #[test]
    fn article_renders_as_at_article_with_journal_and_pages() {
        let bib = entry_to_bibtex(&article());
        assert!(bib.starts_with("@article{schmidt2020klima,"));
        assert!(bib.contains("author = {Schmidt, Anna and Weber, Jan}"));
        assert!(bib.contains("title = {{Das Klima \\& die Stadt}}"));
        assert!(bib.contains("journal = {Zeitschrift für Geographie}"));
        assert!(bib.contains("pages = {100--110}"));
        assert!(bib.contains("doi = {10.1/xyz}"));
    }

    #[test]
    fn book_renders_as_at_book_with_escaped_publisher() {
        let bib = entry_to_bibtex(&book());
        assert!(bib.starts_with("@book{weiss1999buch,"));
        assert!(bib.contains("author = {Weiß, Jan}"));
        assert!(bib.contains("publisher = {Großverlag}"));
    }

    #[test]
    fn web_renders_as_at_online_with_url_and_no_author_field() {
        let bib = entry_to_bibtex(&web());
        assert!(bib.starts_with("@online{stadt2021seite,"));
        assert!(!bib.contains("author ="));
        assert!(bib.contains("url = {https://example.org/seite}"));
    }

    #[test]
    fn to_bibtex_sorts_entries_by_citekey() {
        let rendered = to_bibtex(&[article(), book(), web()]);
        let schmidt_pos = rendered.find("schmidt2020klima").unwrap();
        let stadt_pos = rendered.find("stadt2021seite").unwrap();
        let weiss_pos = rendered.find("weiss1999buch").unwrap();
        assert!(schmidt_pos < stadt_pos);
        assert!(stadt_pos < weiss_pos);
    }
}
