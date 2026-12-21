//! Builds the bibliographic records a project's reference list and
//! `.bib` export are made from: one [`BibSource`] per `sources` row that
//! actually carries bibliographic data (a title plus at least an author
//! or a year), reading the quick-access `sources` columns and, when
//! present, the fuller [`LitRecord`] stored at `meta.literature`.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::db::sources::SourceRecord;
use crate::literature::types::{LitAuthor, LitKind, LitRecord};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BibAuthor {
    pub family: Option<String>,
    pub given: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BibKind {
    Article,
    Book,
    Chapter,
    Thesis,
    Report,
    Preprint,
    Web,
    Other,
}

impl From<LitKind> for BibKind {
    fn from(kind: LitKind) -> Self {
        match kind {
            LitKind::Article => BibKind::Article,
            LitKind::Book => BibKind::Book,
            LitKind::Chapter => BibKind::Chapter,
            LitKind::Thesis => BibKind::Thesis,
            LitKind::Report => BibKind::Report,
            LitKind::Preprint => BibKind::Preprint,
            LitKind::Other => BibKind::Other,
        }
    }
}

/// One project source with enough bibliographic data to format a
/// reference list entry or a BibTeX record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BibSource {
    pub source_id: String,
    pub citekey: String,
    pub kind: BibKind,
    pub title: String,
    pub authors: Vec<BibAuthor>,
    pub year: Option<i32>,
    pub venue: Option<String>,
    pub volume: Option<String>,
    pub issue: Option<String>,
    pub pages: Option<String>,
    pub publisher: Option<String>,
    pub doi: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SourceMeta {
    literature: Option<LitRecord>,
}

fn parse_authors_column(raw: &str) -> Vec<LitAuthor> {
    serde_json::from_str(raw).unwrap_or_default()
}

/// Builds the ordered, deterministic list of [`BibSource`]s for a
/// project's sources: skips anything without at least a title plus an
/// author or a year, and assigns each a unique citekey.
pub fn build_bib_sources(sources: &[SourceRecord]) -> Vec<BibSource> {
    let mut used_keys: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();

    for source in sources {
        let literature = source
            .meta
            .as_deref()
            .and_then(|raw| serde_json::from_str::<SourceMeta>(raw).ok())
            .and_then(|meta| meta.literature);

        let authors: Vec<LitAuthor> = source
            .authors
            .as_deref()
            .map(parse_authors_column)
            .filter(|a| !a.is_empty())
            .or_else(|| literature.as_ref().map(|l| l.authors.clone()))
            .unwrap_or_default();

        let year = source
            .year
            .map(|y| y as i32)
            .or_else(|| literature.as_ref().and_then(|l| l.year));

        if source.title.trim().is_empty() || (authors.is_empty() && year.is_none()) {
            continue;
        }

        let kind = literature
            .as_ref()
            .map(|l| BibKind::from(l.kind))
            .unwrap_or_else(|| match source.kind.as_str() {
                "web" if literature.is_none() => BibKind::Web,
                _ => BibKind::Other,
            });

        let venue = literature.as_ref().and_then(|l| l.venue.clone());
        let volume = literature.as_ref().and_then(|l| l.volume.clone());
        let issue = literature.as_ref().and_then(|l| l.issue.clone());
        let pages = literature.as_ref().and_then(|l| l.pages.clone());
        let publisher = literature.as_ref().and_then(|l| l.publisher.clone());

        let doi = source
            .doi
            .clone()
            .or_else(|| literature.as_ref().and_then(|l| l.doi.clone()));
        let url = source
            .url
            .clone()
            .or_else(|| literature.as_ref().and_then(|l| l.url.clone()));

        let base_key = source
            .citekey
            .clone()
            .unwrap_or_else(|| generate_citekey(&authors, year, &source.title));
        let citekey = uniquify(&mut used_keys, base_key);

        out.push(BibSource {
            source_id: source.id.clone(),
            citekey,
            kind,
            title: source.title.clone(),
            authors: authors
                .into_iter()
                .map(|a| BibAuthor {
                    family: a.family,
                    given: a.given,
                })
                .collect(),
            year,
            venue,
            volume,
            issue,
            pages,
            publisher,
            doi,
            url,
        });
    }

    out.sort_by(|a, b| a.citekey.cmp(&b.citekey));
    out
}

/// Appends `a`, `b`, … to `key` until it is unique within this call's
/// project (deterministic because callers always build the full list in
/// one pass and sort by citekey only afterwards).
fn uniquify(used: &mut HashMap<String, usize>, key: String) -> String {
    let count = used.entry(key.clone()).or_insert(0);
    if *count == 0 {
        *count += 1;
        key
    } else {
        let suffix = *count;
        *count += 1;
        let letter = (b'a' + (suffix - 1) as u8) as char;
        format!("{key}{letter}")
    }
}

/// `<family><year><first significant title word>`, all lower-case ASCII
/// with umlauts transliterated. Falls back to "anon"/"o.j." pieces when
/// the author or year is missing (the record is still included: the
/// caller already required at least one of author/year/title).
fn generate_citekey(authors: &[LitAuthor], year: Option<i32>, title: &str) -> String {
    let family = authors
        .first()
        .and_then(|a| a.family.as_deref())
        .unwrap_or("anon");
    let year_part = year.map(|y| y.to_string()).unwrap_or_default();
    let word = first_significant_word(title);
    transliterate(&format!("{family}{year_part}{word}"))
}

const STOPWORDS: &[&str] = &[
    "the", "a", "an", "der", "die", "das", "ein", "eine", "on", "zur", "zum", "von", "of", "über",
    "zu", "in", "im", "für",
];

fn first_significant_word(title: &str) -> String {
    title
        .split(|c: char| !c.is_alphanumeric())
        .map(|w| w.to_lowercase())
        .find(|w| !w.is_empty() && !STOPWORDS.contains(&w.as_str()))
        .unwrap_or_default()
}

fn transliterate(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            'ä' | 'Ä' => out.push_str("ae"),
            'ö' | 'Ö' => out.push_str("oe"),
            'ü' | 'Ü' => out.push_str("ue"),
            'ß' => out.push_str("ss"),
            c if c.is_ascii_alphanumeric() => out.push(c.to_ascii_lowercase()),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn author(family: &str, given: &str) -> LitAuthor {
        LitAuthor {
            family: Some(family.to_string()),
            given: Some(given.to_string()),
        }
    }

    #[test]
    fn generate_citekey_combines_family_year_and_title_word() {
        let key = generate_citekey(&[author("Müller", "Anna")], Some(2020), "Über das Klima");
        assert_eq!(key, "mueller2020klima");
    }

    #[test]
    fn generate_citekey_skips_stopwords_and_transliterates_sz() {
        let key = generate_citekey(&[author("Weiß", "Jan")], Some(1999), "Die Straße");
        assert_eq!(key, "weiss1999strasse");
    }

    #[test]
    fn generate_citekey_falls_back_without_author_or_year() {
        let key = generate_citekey(&[], None, "Ein Beitrag");
        assert_eq!(key, "anonbeitrag");
    }

    #[test]
    fn uniquify_appends_letters_on_collision() {
        let mut used = HashMap::new();
        assert_eq!(uniquify(&mut used, "chen2021".to_string()), "chen2021");
        assert_eq!(uniquify(&mut used, "chen2021".to_string()), "chen2021a");
        assert_eq!(uniquify(&mut used, "chen2021".to_string()), "chen2021b");
    }
}
