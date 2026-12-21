//! Hybrid search: full-text (FTS5/BM25) and vector (KNN) candidates fused
//! with reciprocal rank fusion, optionally reordered by a reranker.

use std::collections::HashMap;
use std::time::Duration;

use serde::Serialize;
use sqlx::{Row, Sqlite, SqlitePool};

use super::embed::{Embedder, Reranker};
use super::vector;

/// RRF constant. 60 is the value from the original paper and what most
/// hybrid search implementations default to.
const RRF_K: f64 = 60.0;
const FTS_CANDIDATES: usize = 40;
const VECTOR_CANDIDATES: usize = 40;
const FUSED_CANDIDATES: usize = 24;
const MAX_OVERFETCH: usize = 400;
const OVERFETCH_FACTOR: usize = 10;

/// How long a search waits for the query embedding before giving up on
/// the vector half of this request and falling back to full-text-only
/// results. The embedder's mutex is only ever held for one small indexing
/// batch at a time, so this is generous headroom for "stuck behind one
/// batch", not a wait for a whole document to finish indexing.
const QUERY_EMBED_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct SearchParams {
    pub project_id: String,
    pub query: String,
    pub limit: usize,
    pub source_ids: Option<Vec<String>>,
    pub use_reranker: bool,
    /// How long to wait for the query embedding before falling back to
    /// full-text-only results. Defaults to [`QUERY_EMBED_TIMEOUT`];
    /// exposed so tests can shorten it instead of waiting out the real
    /// constant against a deliberately slow embedder.
    pub embed_timeout: Duration,
}

impl SearchParams {
    pub fn new(project_id: impl Into<String>, query: impl Into<String>) -> Self {
        Self {
            project_id: project_id.into(),
            query: query.into(),
            limit: 8,
            source_ids: None,
            use_reranker: true,
            embed_timeout: QUERY_EMBED_TIMEOUT,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ChunkInfo {
    pub id: String,
    pub source_id: String,
    pub ordinal: i64,
    pub text: String,
    pub page_from: Option<i64>,
    pub page_to: Option<i64>,
    pub section: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceInfo {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub authors: Option<serde_json::Value>,
    pub year: Option<i64>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub chunk: ChunkInfo,
    pub source: SourceInfo,
    pub score: f32,
    pub fts_rank: Option<usize>,
    pub vector_rank: Option<usize>,
    pub rerank_score: Option<f32>,
}

/// Builds a safe FTS5 MATCH expression out of free-form user input:
/// tokenises on anything that is not a letter or digit (so quotes,
/// `AND`/`OR`/`NEAR`, `*`, column filters, etc. never reach FTS5 as
/// syntax), drops tokens shorter than 2 characters, quotes every
/// remaining token and joins them with `OR`. Returns `None` when nothing
/// usable is left, so the caller can skip the FTS step entirely instead
/// of sending FTS5 an empty/invalid query.
pub fn build_fts_match(query: &str) -> Option<String> {
    let tokens: Vec<String> = query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() >= 2)
        .map(|s| format!("\"{}\"", s.replace('"', "")))
        .collect();
    if tokens.is_empty() {
        return None;
    }
    Some(tokens.join(" OR "))
}

/// Maps a raw reranker logit onto `0..1` so the UI can show it as a
/// relevance bar. The reranker itself keeps returning raw logits (e.g.
/// `5.9`, `-8.6`) in [`SearchHit::rerank_score`]; only the public `score`
/// field gets this treatment.
fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// Reciprocal rank fusion over any number of ranked id lists. Items
/// present in more than one list accumulate a score from each. Ties are
/// broken by first appearance across the lists, so the fusion is
/// deterministic.
pub fn reciprocal_rank_fusion(lists: &[&[String]], k: f64) -> Vec<(String, f64)> {
    let mut order: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut scores: HashMap<String, f64> = HashMap::new();

    for list in lists {
        for (rank, id) in list.iter().enumerate() {
            let contribution = 1.0 / (k + rank as f64 + 1.0);
            *scores.entry(id.clone()).or_insert(0.0) += contribution;
            if seen.insert(id.clone()) {
                order.push(id.clone());
            }
        }
    }

    let mut result: Vec<(String, f64)> = order
        .into_iter()
        .map(|id| {
            let score = scores[&id];
            (id, score)
        })
        .collect();
    result.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    result
}

async fn fts_candidate_ids(
    pool: &SqlitePool,
    project_id: &str,
    match_expr: &str,
    source_ids: Option<&[String]>,
    limit: usize,
) -> anyhow::Result<Vec<String>> {
    let mut qb: sqlx::QueryBuilder<Sqlite> = sqlx::QueryBuilder::new(
        "SELECT c.id FROM chunks_fts f \
         JOIN chunks c ON c.rowid = f.rowid \
         JOIN sources s ON s.id = c.source_id \
         WHERE f.text MATCH ",
    );
    qb.push_bind(match_expr.to_string());
    qb.push(" AND s.project_id = ");
    qb.push_bind(project_id.to_string());
    qb.push(" AND s.status = 'ready'");
    push_source_filter(&mut qb, source_ids);
    qb.push(" ORDER BY bm25(chunks_fts) LIMIT ");
    qb.push_bind(limit as i64);

    let rows = qb.build().fetch_all(pool).await?;
    rows.into_iter()
        .map(|r| Ok(r.try_get::<String, _>(0)?))
        .collect()
}

fn push_source_filter(qb: &mut sqlx::QueryBuilder<Sqlite>, source_ids: Option<&[String]>) {
    if let Some(ids) = source_ids {
        if ids.is_empty() {
            qb.push(" AND 0");
            return;
        }
        qb.push(" AND c.source_id IN (");
        let mut sep = qb.separated(", ");
        for id in ids {
            sep.push_bind(id.clone());
        }
        qb.push(")");
    }
}

/// Whether the vector half of a search should even be attempted: calls
/// `prepare()` (bounded by `timeout`, the same budget `embed_timeout`
/// gives the query embedding itself) and, if that succeeds, checks
/// `is_ready()`. Any failure - not configured, prepare erroring, prepare
/// timing out, or `is_ready()` still false right after a successful
/// `prepare()` (a mock reporting itself not ready, or a local model still
/// loading) - means the caller should fall back to full-text-only
/// results instead of touching the vector index.
async fn vector_half_ready(embedder: &dyn Embedder, timeout: Duration) -> bool {
    match tokio::time::timeout(timeout, embedder.prepare()).await {
        Ok(Ok(true)) => embedder.is_ready(),
        Ok(Ok(false)) => false,
        Ok(Err(err)) => {
            tracing::warn!(error = %err, "embedder not reachable, falling back to full-text-only results");
            false
        }
        Err(_) => {
            tracing::warn!("embedder prepare timed out, falling back to full-text-only results");
            false
        }
    }
}

async fn vector_candidate_ids(
    pool: &SqlitePool,
    embedder: &dyn Embedder,
    project_id: &str,
    query: &str,
    source_ids: Option<&[String]>,
    limit: usize,
    embed_timeout: Duration,
) -> anyhow::Result<Vec<String>> {
    let qvec = match tokio::time::timeout(embed_timeout, embedder.embed_query(query)).await {
        Ok(Ok(vector)) => vector,
        Ok(Err(err)) => {
            // The embedding service errored (unreachable, bad response,
            // ...); don't fail the whole search over it, fall back to
            // full-text-only.
            tracing::warn!(error = %err, "query embedding failed, falling back to full-text-only results");
            return Ok(Vec::new());
        }
        Err(_) => {
            // Embedder busy (e.g. indexing a long document); don't make
            // this search wait on it, fall back to full-text-only.
            return Ok(Vec::new());
        }
    };
    let overfetch = (limit * OVERFETCH_FACTOR).min(MAX_OVERFETCH);
    let raw = vector::knn_search(pool, &qvec, overfetch).await?;
    if raw.is_empty() {
        return Ok(Vec::new());
    }

    let mut qb: sqlx::QueryBuilder<Sqlite> = sqlx::QueryBuilder::new(
        "SELECT c.id, c.rowid FROM chunks c \
         JOIN sources s ON s.id = c.source_id \
         WHERE s.project_id = ",
    );
    qb.push_bind(project_id.to_string());
    qb.push(" AND s.status = 'ready' AND c.rowid IN (");
    let mut sep = qb.separated(", ");
    for (rowid, _) in &raw {
        sep.push_bind(*rowid);
    }
    qb.push(")");
    push_source_filter(&mut qb, source_ids);

    let rows = qb.build().fetch_all(pool).await?;
    let mut by_rowid: HashMap<i64, String> = HashMap::new();
    for row in rows {
        let id: String = row.try_get(0)?;
        let rowid: i64 = row.try_get(1)?;
        by_rowid.insert(rowid, id);
    }

    Ok(raw
        .into_iter()
        .filter_map(|(rowid, _)| by_rowid.get(&rowid).cloned())
        .take(limit)
        .collect())
}

struct HitRow {
    chunk: ChunkInfo,
    source: SourceInfo,
}

async fn load_hit_rows(
    pool: &SqlitePool,
    ids: &[String],
) -> anyhow::Result<HashMap<String, HitRow>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut qb: sqlx::QueryBuilder<Sqlite> = sqlx::QueryBuilder::new(
        "SELECT c.id, c.source_id, c.ordinal, c.text, c.page_from, c.page_to, c.section, \
         s.title, s.kind, s.authors, s.year, s.url \
         FROM chunks c JOIN sources s ON s.id = c.source_id WHERE c.id IN (",
    );
    let mut sep = qb.separated(", ");
    for id in ids {
        sep.push_bind(id.clone());
    }
    qb.push(")");

    let rows = qb.build().fetch_all(pool).await?;
    let mut map = HashMap::new();
    for row in rows {
        let id: String = row.try_get(0)?;
        let source_id: String = row.try_get(1)?;
        let authors_raw: Option<String> = row.try_get(9)?;
        let hit = HitRow {
            chunk: ChunkInfo {
                id: id.clone(),
                source_id: source_id.clone(),
                ordinal: row.try_get(2)?,
                text: row.try_get(3)?,
                page_from: row.try_get(4)?,
                page_to: row.try_get(5)?,
                section: row.try_get(6)?,
            },
            source: SourceInfo {
                id: source_id,
                title: row.try_get(7)?,
                kind: row.try_get(8)?,
                authors: authors_raw.and_then(|a| serde_json::from_str(&a).ok()),
                year: row.try_get(10)?,
                url: row.try_get(11)?,
            },
        };
        map.insert(id, hit);
    }
    Ok(map)
}

/// Runs the full hybrid search pipeline and returns up to `params.limit`
/// hits, best first.
pub async fn hybrid_search(
    pool: &SqlitePool,
    embedder: Option<&dyn Embedder>,
    reranker: Option<&dyn Reranker>,
    params: SearchParams,
) -> anyhow::Result<Vec<SearchHit>> {
    let limit = params.limit.clamp(1, 50);
    let source_ids = params.source_ids.as_deref();

    let fts_ids = match build_fts_match(&params.query) {
        Some(match_expr) => {
            fts_candidate_ids(
                pool,
                &params.project_id,
                &match_expr,
                source_ids,
                FTS_CANDIDATES,
            )
            .await?
        }
        None => Vec::new(),
    };

    let vector_ids = match embedder {
        Some(embedder) if vector_half_ready(embedder, params.embed_timeout).await => {
            // Read-only: a search must never create, drop or rebuild the
            // vector table itself (that's `retrieval::sync_vector_index`'s
            // job, run once at startup and once in the background after a
            // `embedding.*` setting changes). If the table doesn't match
            // what `embedder` currently reports, that sync just hasn't
            // caught up yet - fall back to full-text-only for this search
            // rather than touch the index from here.
            match vector::index_matches_embedder(pool, embedder).await {
                Ok(true) => vector_candidate_ids(
                    pool,
                    embedder,
                    &params.project_id,
                    &params.query,
                    source_ids,
                    VECTOR_CANDIDATES,
                    params.embed_timeout,
                )
                .await
                .unwrap_or_else(|err| {
                    tracing::warn!(error = %err, "vector search failed, falling back to full-text-only results");
                    Vec::new()
                }),
                Ok(false) => Vec::new(),
                Err(err) => {
                    tracing::warn!(error = %err, "failed to check the vector index, falling back to full-text-only results");
                    Vec::new()
                }
            }
        }
        _ => Vec::new(),
    };

    let fused = reciprocal_rank_fusion(&[&fts_ids, &vector_ids], RRF_K);
    let top: Vec<(String, f64)> = fused.into_iter().take(FUSED_CANDIDATES).collect();
    let top_ids: Vec<String> = top.iter().map(|(id, _)| id.clone()).collect();

    let mut rows = load_hit_rows(pool, &top_ids).await?;

    let mut hits: Vec<SearchHit> = top
        .into_iter()
        .filter_map(|(id, score)| {
            let row = rows.remove(&id)?;
            Some(SearchHit {
                chunk: row.chunk,
                source: row.source,
                score: score as f32,
                fts_rank: fts_ids.iter().position(|x| x == &id),
                vector_rank: vector_ids.iter().position(|x| x == &id),
                rerank_score: None,
            })
        })
        .collect();

    if params.use_reranker {
        if let Some(reranker) = reranker.filter(|r| r.is_ready()) {
            let docs: Vec<String> = hits.iter().map(|h| h.chunk.text.clone()).collect();
            if !docs.is_empty() {
                let scores = reranker.rerank(&params.query, docs).await?;
                for (hit, score) in hits.iter_mut().zip(scores) {
                    hit.rerank_score = Some(score);
                    hit.score = sigmoid(score);
                }
                hits.sort_by(|a, b| {
                    b.score
                        .partial_cmp(&a.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            }
        }
    }

    hits.truncate(limit);
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn rrf_prefers_items_ranked_well_in_both_lists() {
        let a = ids(&["x", "y", "z"]);
        let b = ids(&["y", "x", "z"]);
        let fused = reciprocal_rank_fusion(&[&a, &b], 60.0);
        assert_eq!(fused[0].0, "x");
        assert_eq!(fused[1].0, "y");
        assert_eq!(fused[2].0, "z");
    }

    #[test]
    fn rrf_keeps_items_only_present_in_one_list() {
        let a = ids(&["x"]);
        let b: Vec<String> = Vec::new();
        let fused = reciprocal_rank_fusion(&[&a, &b], 60.0);
        assert_eq!(fused.len(), 1);
        assert_eq!(fused[0].0, "x");
    }

    #[test]
    fn rrf_breaks_ties_by_first_appearance() {
        let a: Vec<String> = Vec::new();
        let b = ids(&["first", "second"]);
        let fused = reciprocal_rank_fusion(&[&a, &b], 60.0);
        // both only in b, at different ranks, so no real tie here; check
        // a genuine tie instead: two disjoint singleton lists.
        let c = ids(&["only-c"]);
        let d = ids(&["only-d"]);
        let fused_tied = reciprocal_rank_fusion(&[&c, &d], 60.0);
        assert_eq!(fused_tied[0].0, "only-c");
        assert_eq!(fused_tied[1].0, "only-d");
        assert_eq!(fused[0].0, "first");
    }

    #[test]
    fn fts_match_quotes_tokens_and_drops_short_ones() {
        let expr = build_fts_match("Kündigungsfrist a Vertrag").unwrap();
        assert_eq!(expr, "\"kündigungsfrist\" OR \"vertrag\"");
    }

    #[test]
    fn fts_match_neutralises_operators_and_quotes() {
        let expr = build_fts_match("foo\" OR bar* AND NEAR(baz)").unwrap();
        assert!(!expr.contains('*'));
        assert!(expr.contains("\"foo\""));
        assert!(expr.contains("\"bar\""));
        assert!(expr.contains("\"and\""));
        assert!(expr.contains("\"near\""));
        assert!(expr.contains("\"baz\""));
    }

    #[test]
    fn sigmoid_maps_raw_logits_into_zero_one() {
        assert!((sigmoid(0.0) - 0.5).abs() < 1e-6);
        assert!(sigmoid(5.9) > 0.99);
        assert!(sigmoid(-8.6) < 0.01);
    }

    #[test]
    fn fts_match_is_none_for_empty_or_too_short_query() {
        assert!(build_fts_match("").is_none());
        assert!(build_fts_match("a i").is_none());
    }

    #[tokio::test]
    async fn hybrid_search_never_drops_the_vector_table_when_the_embedder_changed() {
        use crate::db::{init_test_pool, projects, sources};
        use crate::retrieval::mock::HashEmbedder;
        use crate::sources::chunking::ChunkDraft;

        vector::ensure_vec_extension_registered();
        let pool = init_test_pool().await;
        let project = projects::create(&pool, "p", "research", None, None, None)
            .await
            .unwrap();
        let source = sources::create(&pool, &project.id, "text", "note", None)
            .await
            .unwrap();
        sources::replace_chunks(
            &pool,
            &source.id,
            &[ChunkDraft {
                ordinal: 0,
                text: "Städtische Wärmeinsel im Sommer".to_string(),
                page_from: None,
                page_to: None,
                section: None,
                token_count: 4,
            }],
        )
        .await
        .unwrap();
        sources::set_status(&pool, &source.id, "ready", None)
            .await
            .unwrap();

        let rowid: i64 = sqlx::query_scalar("SELECT rowid FROM chunks WHERE source_id = ?1")
            .bind(&source.id)
            .fetch_one(&pool)
            .await
            .unwrap();

        let embedder_a = HashEmbedder::new(8);
        vector::ensure_index_for_embedder(&pool, &embedder_a)
            .await
            .unwrap();
        let vec_a = embedder_a
            .embed_query("Städtische Wärmeinsel im Sommer")
            .await
            .unwrap();
        vector::upsert_vectors(&pool, &[(rowid, vec_a)])
            .await
            .unwrap();
        assert_eq!(vector::vector_count(&pool).await.unwrap(), 1);

        let mut params = SearchParams::new(project.id.clone(), "Wärmeinsel".to_string());
        params.use_reranker = false;
        let hits = hybrid_search(&pool, Some(&embedder_a as &dyn Embedder), None, params)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(
            hits[0].vector_rank.is_some(),
            "vector half should contribute while the index matches"
        );

        // A different embedder (as if `embedding.model` had just been
        // changed) - `hybrid_search` must fall back to full-text-only
        // instead of ever touching the table itself.
        let embedder_b = HashEmbedder::new(16);
        let mut params2 = SearchParams::new(project.id.clone(), "Wärmeinsel".to_string());
        params2.use_reranker = false;
        let hits2 = hybrid_search(&pool, Some(&embedder_b as &dyn Embedder), None, params2)
            .await
            .unwrap();
        assert_eq!(hits2.len(), 1, "full-text still finds the chunk");
        assert!(
            hits2[0].vector_rank.is_none(),
            "vector half must be skipped, not rebuilt, for the mismatched embedder"
        );
        assert_eq!(
            vector::vector_count(&pool).await.unwrap(),
            1,
            "the search itself must never drop the vector table"
        );
    }
}
