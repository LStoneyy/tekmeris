//! Shared types for the Zotero integration: one item as the Zotero API
//! returns it, plus a conversion into the literature module's
//! [`LitRecord`] so both import paths share the same `Source` creation
//! code.

use serde::{Deserialize, Serialize};

use crate::literature::types::{LitAuthor, LitKind, LitRecord};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ZoteroCreator {
    pub family: Option<String>,
    pub given: Option<String>,
    pub creator_type: String,
}

/// One item from a Zotero library (local or web API), already parsed out
/// of the provider's raw JSON shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ZoteroItem {
    pub key: String,
    pub item_type: String,
    pub title: String,
    #[serde(default)]
    pub creators: Vec<ZoteroCreator>,
    pub year: Option<i32>,
    pub date: Option<String>,
    pub doi: Option<String>,
    pub url: Option<String>,
    pub publication_title: Option<String>,
    pub volume: Option<String>,
    pub issue: Option<String>,
    pub pages: Option<String>,
    pub publisher: Option<String>,
    pub place: Option<String>,
    pub abstract_note: Option<String>,
    pub citekey: Option<String>,
    pub pdf_attachment_key: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Picks out a leading four-digit year from a free-form Zotero `date`
/// field (e.g. `"2019-03-05"`, `"March 2019"`, `"2019"`).
fn year_from_date(date: &str) -> Option<i32> {
    let digits: String = date.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.len() == 4 {
        digits.parse().ok()
    } else {
        date.split(|c: char| !c.is_ascii_digit())
            .find(|part| part.len() == 4)
            .and_then(|part| part.parse().ok())
    }
}

impl ZoteroItem {
    /// The item's year, preferring the already-parsed `year` field and
    /// falling back to extracting one from `date`.
    pub fn resolved_year(&self) -> Option<i32> {
        self.year
            .or_else(|| self.date.as_deref().and_then(year_from_date))
    }

    fn kind(&self) -> LitKind {
        match self.item_type.as_str() {
            "journalArticle" | "magazineArticle" | "newspaperArticle" => LitKind::Article,
            "book" => LitKind::Book,
            "bookSection" => LitKind::Chapter,
            "thesis" => LitKind::Thesis,
            "report" => LitKind::Report,
            "preprint" => LitKind::Preprint,
            _ => LitKind::Other,
        }
    }

    /// Converts this item into the shared [`LitRecord`] shape so the
    /// literature import helpers (de-duplication, `Source` creation,
    /// reference-only chunking) can be reused for Zotero imports too.
    pub fn to_lit_record(&self) -> LitRecord {
        let authors = self
            .creators
            .iter()
            .filter(|c| c.creator_type == "author" || c.creator_type.is_empty())
            .map(|c| LitAuthor {
                family: c.family.clone(),
                given: c.given.clone(),
            })
            .collect();
        LitRecord {
            title: self.title.clone(),
            authors,
            year: self.resolved_year(),
            doi: self.doi.clone(),
            venue: self.publication_title.clone(),
            volume: self.volume.clone(),
            issue: self.issue.clone(),
            pages: self.pages.clone(),
            publisher: self.publisher.clone(),
            kind: self.kind(),
            abstract_text: self.abstract_note.clone(),
            url: self.url.clone(),
            oa_pdf_url: None,
            cited_by: None,
            providers: vec!["zotero".to_string()],
            provider_ids: Default::default(),
        }
    }
}

/// Current reachability of the configured Zotero endpoint, for the
/// status API/tools.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZoteroStatus {
    pub reachable: bool,
    /// Whether the Better BibTeX JSON-RPC endpoint answered (local API
    /// only; always `false` for the web API).
    pub better_bibtex: bool,
    pub message: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_article() -> ZoteroItem {
        ZoteroItem {
            key: "ABCD1234".to_string(),
            item_type: "journalArticle".to_string(),
            title: "Das Gedächtnis der Stadt".to_string(),
            creators: vec![ZoteroCreator {
                family: Some("Müller".to_string()),
                given: Some("Anna".to_string()),
                creator_type: "author".to_string(),
            }],
            year: None,
            date: Some("2019-03-05".to_string()),
            doi: Some("10.1234/abc".to_string()),
            url: Some("https://example.org/article".to_string()),
            publication_title: Some("Zeitschrift für Erinnerung".to_string()),
            volume: Some("12".to_string()),
            issue: Some("3".to_string()),
            pages: Some("45-67".to_string()),
            publisher: None,
            place: None,
            abstract_note: Some("Ein Abstract.".to_string()),
            citekey: Some("mueller2019gedaechtnis".to_string()),
            pdf_attachment_key: Some("PDFKEY1".to_string()),
            tags: vec!["Erinnerung".to_string()],
        }
    }

    fn sample_book() -> ZoteroItem {
        ZoteroItem {
            key: "BOOK0001".to_string(),
            item_type: "book".to_string(),
            title: "Grundlagen der Erinnerungskultur".to_string(),
            creators: vec![ZoteroCreator {
                family: Some("Schmidt".to_string()),
                given: Some("Jonas".to_string()),
                creator_type: "author".to_string(),
            }],
            year: Some(2015),
            date: None,
            doi: None,
            url: None,
            publication_title: None,
            volume: None,
            issue: None,
            pages: None,
            publisher: Some("Beispielverlag".to_string()),
            place: Some("Berlin".to_string()),
            abstract_note: None,
            citekey: None,
            pdf_attachment_key: None,
            tags: vec![],
        }
    }

    #[test]
    fn year_from_date_extracts_leading_year() {
        assert_eq!(year_from_date("2019-03-05"), Some(2019));
        assert_eq!(year_from_date("March 2019"), Some(2019));
        assert_eq!(year_from_date(""), None);
    }

    #[test]
    fn resolved_year_prefers_explicit_year_field() {
        let mut item = sample_article();
        item.year = Some(2021);
        assert_eq!(item.resolved_year(), Some(2021));
    }

    #[test]
    fn resolved_year_falls_back_to_the_date_field() {
        assert_eq!(sample_article().resolved_year(), Some(2019));
    }

    #[test]
    fn to_lit_record_maps_a_journal_article() {
        let record = sample_article().to_lit_record();
        assert_eq!(record.title, "Das Gedächtnis der Stadt");
        assert_eq!(record.authors.len(), 1);
        assert_eq!(record.authors[0].family.as_deref(), Some("Müller"));
        assert_eq!(record.year, Some(2019));
        assert_eq!(record.doi.as_deref(), Some("10.1234/abc"));
        assert_eq!(record.venue.as_deref(), Some("Zeitschrift für Erinnerung"));
        assert_eq!(record.kind, LitKind::Article);
        assert_eq!(record.providers, vec!["zotero".to_string()]);
    }

    #[test]
    fn to_lit_record_maps_a_book() {
        let record = sample_book().to_lit_record();
        assert_eq!(record.kind, LitKind::Book);
        assert_eq!(record.year, Some(2015));
        assert_eq!(record.publisher.as_deref(), Some("Beispielverlag"));
        assert!(record.doi.is_none());
    }
}
