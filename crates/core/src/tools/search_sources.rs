use std::collections::HashSet;

use async_trait::async_trait;
use serde_json::json;

use crate::harness::citations::{format_excerpts, CitationEntry};
use crate::retrieval::search::{hybrid_search, SearchParams};

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

pub struct SearchSourcesTool;

#[async_trait]
impl Tool for SearchSourcesTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "search_sources",
            description:
                "Durchsucht die Quellen dieses Projekts nach Textstellen, die zur Anfrage passen."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "minLength": 2,
                        "description": "Wonach in den Projektquellen gesucht werden soll."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 12,
                        "default": 6
                    },
                    "source_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Nur diese Quellen durchsuchen, statt aller Projektquellen."
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(
        &self,
        ctx: &ToolContext<'_>,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let query = args
            .get("query")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArguments("query fehlt".to_string()))?;
        let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(6) as usize;
        let source_ids = args
            .get("source_ids")
            .and_then(|v| v.as_array())
            .map(|ids| {
                ids.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect::<Vec<_>>()
            });

        let designation = extract_designation(query);

        let mut params = SearchParams::new(ctx.project_id, query);
        // A query naming an exact paragraph/Absatz (`"§ 14 Abs. 4 UStG"`)
        // widens the candidate pool so the boost below can actually move
        // that Absatz to the front even when plain relevance ranking
        // would have placed it outside the requested `limit`.
        params.limit = if designation.is_some() {
            limit.max(12)
        } else {
            limit
        };
        params.source_ids = source_ids;

        let mut hits = hybrid_search(
            &ctx.state.pool,
            ctx.state.embedder.as_deref(),
            ctx.state.reranker.as_deref(),
            params,
        )
        .await
        .map_err(|e| {
            ToolError::Failed(format!("Suche in den Projektquellen fehlgeschlagen: {e}"))
        })?;

        if let Some(designation) = &designation {
            // Stable sort: an exact `section` match for the designation
            // the query named moves to the front, otherwise the existing
            // relevance order is kept.
            hits.sort_by_key(|hit| hit.chunk.section.as_deref() != Some(designation.as_str()));
        }
        hits.truncate(limit);

        if hits.is_empty() {
            return Ok(ToolOutput {
                content: "Keine passenden Stellen in den Projektquellen gefunden.".to_string(),
                summary: "Keine Treffer in den Projektquellen".to_string(),
                citations: Vec::new(),
                data: json!({ "hits": [] }),
            });
        }

        let mut registry = ctx.citations.lock().await;
        let mut entries_with_text = Vec::with_capacity(hits.len());
        let mut citations = Vec::with_capacity(hits.len());
        let mut hit_data = Vec::with_capacity(hits.len());
        let mut distinct_sources = HashSet::new();

        for hit in &hits {
            let chunk = &hit.chunk;
            let source = &hit.source;
            distinct_sources.insert(source.id.clone());

            let label = registry.label_for(&chunk.id, || CitationEntry {
                label: String::new(),
                chunk_id: chunk.id.clone(),
                source_id: source.id.clone(),
                source_title: source.title.clone(),
                source_kind: source.kind.clone(),
                page_from: chunk.page_from,
                page_to: chunk.page_to,
                section: chunk.section.clone(),
                url: source.url.clone(),
            });
            let entry = registry
                .get(&label)
                .cloned()
                .expect("just registered above");

            hit_data.push(json!({
                "label": entry.label,
                "source_id": source.id,
                "source_title": source.title,
                "page_from": chunk.page_from,
                "page_to": chunk.page_to,
                "score": hit.score,
            }));
            entries_with_text.push((entry.clone(), chunk.text.clone()));
            citations.push(entry);
        }
        drop(registry);

        Ok(ToolOutput {
            content: format_excerpts(&entries_with_text),
            summary: format!(
                "{} Fundstellen in {} {}",
                hits.len(),
                distinct_sources.len(),
                if distinct_sources.len() == 1 {
                    "Quelle"
                } else {
                    "Quellen"
                }
            ),
            citations,
            data: json!({ "hits": hit_data }),
        })
    }
}

/// Extracts a precise law designation (`"§ 14 Abs. 4"`, or just `"§ 19"`
/// without an Absatz) from a free-form query like `"§ 14 Abs. 4 UStG"`,
/// in the same shape `legal::import` stores as a chunk's `section`. Used
/// to boost an exact Absatz match to the front of the results, since
/// ordinary relevance ranking otherwise treats "§ 14 Abs. 4" and "§ 14
/// Abs. 5" as near-identical text.
fn extract_designation(query: &str) -> Option<String> {
    let after_section = query.split_once('§')?.1;
    let after_section = after_section.trim_start();
    let num_end = after_section
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(after_section.len());
    let para_num = &after_section[..num_end];
    if para_num.is_empty() || !para_num.as_bytes()[0].is_ascii_digit() {
        return None;
    }

    let mut designation = format!("§ {para_num}");
    let rest = &after_section[num_end..];
    let lower = rest.to_ascii_lowercase();
    if let Some(abs_pos) = lower.find("abs") {
        let after_abs = rest[abs_pos + "abs".len()..].trim_start_matches(['.', ' ']);
        let abs_end = after_abs
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(after_abs.len());
        let abs_num = &after_abs[..abs_end];
        if !abs_num.is_empty() && abs_num.as_bytes()[0].is_ascii_digit() {
            designation = format!("{designation} Abs. {abs_num}");
        }
    }
    Some(designation)
}

#[cfg(test)]
mod designation_tests {
    use super::extract_designation;

    #[test]
    fn extracts_paragraph_and_absatz() {
        assert_eq!(
            extract_designation("§ 14 Abs. 4 UStG"),
            Some("§ 14 Abs. 4".to_string())
        );
    }

    #[test]
    fn extracts_paragraph_without_absatz() {
        assert_eq!(extract_designation("§ 19 UStG"), Some("§ 19".to_string()));
    }

    #[test]
    fn works_without_whitespace_or_dot() {
        assert_eq!(
            extract_designation("§14 Abs4 UStG"),
            Some("§ 14 Abs. 4".to_string())
        );
    }

    #[test]
    fn returns_none_without_a_paragraph_sign() {
        assert_eq!(extract_designation("Kleinunternehmerregelung"), None);
    }
}
