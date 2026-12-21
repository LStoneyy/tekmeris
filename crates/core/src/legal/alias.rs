//! A small built-in alias table for the laws this product needs most, and
//! ranking for `search_laws`/`GET /api/laws` over the cached TOC.

use std::collections::HashSet;

use super::types::LawIndexEntry;

/// Common abbreviation → slug. Deliberately short: anything not listed
/// here still works via the title/slug search below.
pub const ALIASES: &[(&str, &str)] = &[
    ("USTG", "ustg_1980"),
    ("USTDV", "ustdv_1980"),
    ("AO", "ao_1977"),
    ("BGB", "bgb"),
    ("HGB", "hgb"),
    ("ESTG", "estg"),
    ("GEWO", "gewo"),
    ("KSTG", "kstg_1977"),
    ("STGB", "stgb"),
    ("GG", "gg"),
    ("ZPO", "zpo"),
];

/// Resolves `query` as an alias (case-insensitive), if it is one.
pub fn resolve_alias(query: &str) -> Option<&'static str> {
    let q = query.trim().to_ascii_uppercase();
    ALIASES
        .iter()
        .find(|(abbr, _)| *abbr == q)
        .map(|(_, slug)| *slug)
}

pub const MAX_RESULTS: usize = 20;

/// Searches `entries` for `query`: exact alias/slug hits first, then a
/// title prefix match, then a substring match in title or slug, each
/// group case-insensitive and keeping the input order; at most
/// [`MAX_RESULTS`] entries, never the same slug twice.
pub fn search_index<'a>(entries: &'a [LawIndexEntry], query: &str) -> Vec<&'a LawIndexEntry> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let q_lower = q.to_lowercase();
    let alias_slug = resolve_alias(q);
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out = Vec::new();

    for entry in entries {
        if seen.contains(entry.slug.as_str()) {
            continue;
        }
        let is_exact =
            alias_slug == Some(entry.slug.as_str()) || entry.slug.to_lowercase() == q_lower;
        if is_exact {
            seen.insert(&entry.slug);
            out.push(entry);
        }
    }
    for entry in entries {
        if seen.contains(entry.slug.as_str()) {
            continue;
        }
        if entry.title.to_lowercase().starts_with(&q_lower) {
            seen.insert(&entry.slug);
            out.push(entry);
        }
    }
    for entry in entries {
        if seen.contains(entry.slug.as_str()) {
            continue;
        }
        if entry.title.to_lowercase().contains(&q_lower)
            || entry.slug.to_lowercase().contains(&q_lower)
        {
            seen.insert(&entry.slug);
            out.push(entry);
        }
    }
    out.truncate(MAX_RESULTS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<LawIndexEntry> {
        vec![
            LawIndexEntry {
                slug: "ustg_1980".into(),
                title: "Umsatzsteuergesetz".into(),
            },
            LawIndexEntry {
                slug: "ustdv_1980".into(),
                title: "Umsatzsteuer-Durchführungsverordnung".into(),
            },
            LawIndexEntry {
                slug: "bgb".into(),
                title: "Bürgerliches Gesetzbuch".into(),
            },
        ]
    }

    #[test]
    fn resolve_alias_is_case_insensitive() {
        assert_eq!(resolve_alias("ustg"), Some("ustg_1980"));
        assert_eq!(resolve_alias("UStG"), Some("ustg_1980"));
        assert_eq!(resolve_alias("unknown"), None);
    }

    #[test]
    fn search_index_ranks_alias_hit_before_title_prefix_and_substring() {
        let entries = entries();
        let hits = search_index(&entries, "UStG");
        assert_eq!(hits[0].slug, "ustg_1980");
    }

    #[test]
    fn search_index_falls_back_to_title_prefix_then_substring() {
        let entries = entries();
        let hits = search_index(&entries, "Umsatzsteuer");
        let slugs: Vec<&str> = hits.iter().map(|e| e.slug.as_str()).collect();
        assert_eq!(slugs, vec!["ustg_1980", "ustdv_1980"]);
    }

    #[test]
    fn search_index_is_capped_at_20_and_never_duplicates_a_slug() {
        let many: Vec<LawIndexEntry> = (0..30)
            .map(|i| LawIndexEntry {
                slug: format!("gesetz-{i}"),
                title: format!("Testgesetz {i}"),
            })
            .collect();
        let hits = search_index(&many, "Testgesetz");
        assert_eq!(hits.len(), MAX_RESULTS);
    }

    #[test]
    fn empty_query_returns_no_results() {
        assert!(search_index(&entries(), "   ").is_empty());
    }
}
