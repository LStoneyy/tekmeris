//! Runs every configured provider concurrently, merges and de-duplicates
//! their hits, and ranks the result by reciprocal-rank fusion so a paper
//! several providers agree on floats to the top.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;

use super::providers::{LitError, LiteratureProvider};
use super::types::{normalize_doi, normalize_title, LitRecord};

/// One provider's search failing, kept apart from the merged records so
/// a caller can still show whatever the other providers did find.
#[derive(Debug, Clone, Serialize)]
pub struct ProviderError {
    pub provider: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct LitSearchResult {
    pub records: Vec<LitRecord>,
    pub provider_errors: Vec<ProviderError>,
}

/// Reciprocal-rank-fusion constant: high enough that a low rank still
/// contributes a little, without letting rank 1 from one provider
/// completely dominate a record several providers found further down.
const RRF_K: f64 = 60.0;

fn merge_record_into(existing: &mut LitRecord, incoming: LitRecord) {
    if existing.title.trim().is_empty() {
        existing.title = incoming.title;
    }
    if existing.doi.is_none() {
        existing.doi = incoming.doi;
    }
    if existing.year.is_none() {
        existing.year = incoming.year;
    }
    if existing.venue.is_none() {
        existing.venue = incoming.venue;
    }
    if existing.volume.is_none() {
        existing.volume = incoming.volume;
    }
    if existing.issue.is_none() {
        existing.issue = incoming.issue;
    }
    if existing.pages.is_none() {
        existing.pages = incoming.pages;
    }
    if existing.publisher.is_none() {
        existing.publisher = incoming.publisher;
    }
    if existing.abstract_text.is_none() {
        existing.abstract_text = incoming.abstract_text;
    }
    if existing.url.is_none() {
        existing.url = incoming.url;
    }
    if existing.oa_pdf_url.is_none() {
        existing.oa_pdf_url = incoming.oa_pdf_url;
    }
    if existing.cited_by.is_none() {
        existing.cited_by = incoming.cited_by;
    }
    if existing.authors.is_empty() {
        existing.authors = incoming.authors;
    }
    for p in incoming.providers {
        if !existing.providers.contains(&p) {
            existing.providers.push(p);
        }
    }
    for (k, v) in incoming.provider_ids {
        existing.provider_ids.entry(k).or_insert(v);
    }
}

/// De-duplication key for one record: the normalised DOI when present,
/// otherwise normalised title + year.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum DedupeKey {
    Doi(String),
    TitleYear(String, Option<i32>),
}

fn dedupe_key(record: &LitRecord) -> DedupeKey {
    match record
        .doi
        .as_deref()
        .map(normalize_doi)
        .filter(|d| !d.is_empty())
    {
        Some(doi) => DedupeKey::Doi(doi),
        None => DedupeKey::TitleYear(normalize_title(&record.title), record.year),
    }
}

/// Runs every provider's `search` concurrently, merges records that are
/// the same paper (by DOI, falling back to title+year), ranks the result
/// by reciprocal-rank fusion over each provider's own order, and
/// truncates to `limit`. A provider that errors contributes nothing but
/// its entry in `provider_errors`; it never fails the whole search.
pub async fn search_all(
    providers: &[Arc<dyn LiteratureProvider>],
    query: &str,
    limit: usize,
) -> LitSearchResult {
    let futures = providers.iter().map(|provider| {
        let provider = provider.clone();
        let query = query.to_string();
        async move {
            let name = provider.name();
            (name, provider.search(&query, limit).await)
        }
    });
    let outcomes: Vec<(&str, Result<Vec<LitRecord>, LitError>)> =
        futures::future::join_all(futures).await;

    let mut provider_errors = Vec::new();
    let mut merged: Vec<LitRecord> = Vec::new();
    let mut scores: HashMap<usize, f64> = HashMap::new();
    let mut index_by_key: HashMap<DedupeKey, usize> = HashMap::new();

    for (name, outcome) in outcomes {
        match outcome {
            Err(err) => provider_errors.push(ProviderError {
                provider: name.to_string(),
                message: err.to_string(),
            }),
            Ok(records) => {
                for (rank, record) in records.into_iter().enumerate() {
                    let rrf_score = 1.0 / (RRF_K + rank as f64 + 1.0);
                    let key = dedupe_key(&record);
                    match index_by_key.get(&key).copied() {
                        Some(idx) => {
                            merge_record_into(&mut merged[idx], record);
                            *scores.entry(idx).or_insert(0.0) += rrf_score;
                        }
                        None => {
                            let idx = merged.len();
                            index_by_key.insert(key, idx);
                            merged.push(record);
                            scores.insert(idx, rrf_score);
                        }
                    }
                }
            }
        }
    }

    let mut ranked: Vec<(usize, LitRecord)> = merged.into_iter().enumerate().collect();
    ranked.sort_by(|(ia, _), (ib, _)| {
        let sa = scores.get(ia).copied().unwrap_or(0.0);
        let sb = scores.get(ib).copied().unwrap_or(0.0);
        sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
    });
    let records = ranked.into_iter().map(|(_, r)| r).take(limit).collect();

    LitSearchResult {
        records,
        provider_errors,
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use super::*;

    struct ScriptedProvider {
        name: &'static str,
        records: Vec<LitRecord>,
    }

    #[async_trait]
    impl LiteratureProvider for ScriptedProvider {
        fn name(&self) -> &'static str {
            self.name
        }

        async fn search(&self, _query: &str, _limit: usize) -> Result<Vec<LitRecord>, LitError> {
            Ok(self.records.clone())
        }
    }

    struct FailingProvider {
        name: &'static str,
    }

    #[async_trait]
    impl LiteratureProvider for FailingProvider {
        fn name(&self) -> &'static str {
            self.name
        }

        async fn search(&self, _query: &str, _limit: usize) -> Result<Vec<LitRecord>, LitError> {
            Err(LitError::Upstream("boom".to_string()))
        }
    }

    fn record(title: &str, doi: Option<&str>, year: Option<i32>, provider: &str) -> LitRecord {
        LitRecord {
            title: title.to_string(),
            doi: doi.map(|d| d.to_string()),
            year,
            providers: vec![provider.to_string()],
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn dedupes_by_doi_across_providers_and_unions_provider_lists() {
        let providers: Vec<Arc<dyn LiteratureProvider>> = vec![
            Arc::new(ScriptedProvider {
                name: "a",
                records: vec![record("Urban Heat", Some("10.1/x"), Some(2020), "a")],
            }),
            Arc::new(ScriptedProvider {
                name: "b",
                records: vec![record(
                    "Urban Heat",
                    Some("https://doi.org/10.1/X"),
                    Some(2020),
                    "b",
                )],
            }),
        ];
        let result = search_all(&providers, "urban heat", 10).await;
        assert_eq!(result.records.len(), 1);
        assert_eq!(result.records[0].providers, vec!["a", "b"]);
    }

    #[tokio::test]
    async fn dedupes_by_title_and_year_when_no_doi() {
        let providers: Vec<Arc<dyn LiteratureProvider>> = vec![
            Arc::new(ScriptedProvider {
                name: "a",
                records: vec![record("City Climate Study", None, Some(2021), "a")],
            }),
            Arc::new(ScriptedProvider {
                name: "b",
                records: vec![record("  City, Climate Study!", None, Some(2021), "b")],
            }),
        ];
        let result = search_all(&providers, "q", 10).await;
        assert_eq!(result.records.len(), 1);
    }

    #[tokio::test]
    async fn a_failing_provider_does_not_fail_the_whole_search() {
        let providers: Vec<Arc<dyn LiteratureProvider>> = vec![
            Arc::new(ScriptedProvider {
                name: "a",
                records: vec![record("Found Paper", Some("10.1/x"), Some(2020), "a")],
            }),
            Arc::new(FailingProvider { name: "b" }),
        ];
        let result = search_all(&providers, "q", 10).await;
        assert_eq!(result.records.len(), 1);
        assert_eq!(result.provider_errors.len(), 1);
        assert_eq!(result.provider_errors[0].provider, "b");
    }

    #[tokio::test]
    async fn a_record_found_by_two_providers_outranks_one_found_by_only_one() {
        let providers: Vec<Arc<dyn LiteratureProvider>> = vec![
            Arc::new(ScriptedProvider {
                name: "a",
                records: vec![
                    record("Only A", Some("10.1/only-a"), Some(2020), "a"),
                    record("Shared", Some("10.1/shared"), Some(2020), "a"),
                ],
            }),
            Arc::new(ScriptedProvider {
                name: "b",
                records: vec![record("Shared", Some("10.1/shared"), Some(2020), "b")],
            }),
        ];
        let result = search_all(&providers, "q", 10).await;
        assert_eq!(result.records[0].title, "Shared");
    }

    #[tokio::test]
    async fn truncates_to_limit() {
        let providers: Vec<Arc<dyn LiteratureProvider>> = vec![Arc::new(ScriptedProvider {
            name: "a",
            records: vec![
                record("One", Some("10.1/1"), Some(2020), "a"),
                record("Two", Some("10.1/2"), Some(2020), "a"),
                record("Three", Some("10.1/3"), Some(2020), "a"),
            ],
        })];
        let result = search_all(&providers, "q", 2).await;
        assert_eq!(result.records.len(), 2);
    }
}
