//! Deterministic, offline-only `Embedder`/`Reranker` implementations. Used
//! as the default in tests and whenever no real model is configured, and
//! exported for integration tests outside this crate too.

use std::collections::HashSet;

use async_trait::async_trait;
use sha2::{Digest, Sha256};

use super::embed::{Embedder, Reranker};

/// Splits on anything that isn't a Unicode letter or digit, lower-cases
/// first so matching is case-insensitive, and drops empty pieces.
pub(crate) fn tokenize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

/// A bag-of-words hashing embedder: every token is hashed into one of
/// `dim` buckets and the resulting counts are L2-normalised. Not a real
/// semantic embedding, but texts sharing vocabulary end up with a higher
/// cosine similarity than unrelated ones, which is all the test suite
/// needs to exercise the vector index end to end without downloading a
/// model or touching the network.
#[derive(Debug, Clone)]
pub struct HashEmbedder {
    pub dim: usize,
}

impl HashEmbedder {
    pub fn new(dim: usize) -> Self {
        Self { dim }
    }

    fn embed_one(&self, text: &str) -> Vec<f32> {
        let mut v = vec![0f32; self.dim];
        for token in tokenize(text) {
            let mut hasher = Sha256::new();
            hasher.update(token.as_bytes());
            let digest = hasher.finalize();
            let mut bucket_bytes = [0u8; 8];
            bucket_bytes.copy_from_slice(&digest[0..8]);
            let bucket = (u64::from_le_bytes(bucket_bytes) as usize) % self.dim;
            v[bucket] += 1.0;
        }
        let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            for x in v.iter_mut() {
                *x /= norm;
            }
        }
        v
    }
}

#[async_trait]
impl Embedder for HashEmbedder {
    fn id(&self) -> String {
        format!("hash-{}", self.dim)
    }

    fn dim(&self) -> usize {
        self.dim
    }

    async fn embed_passages(&self, texts: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>> {
        Ok(texts.iter().map(|t| self.embed_one(t)).collect())
    }

    async fn embed_query(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        Ok(self.embed_one(text))
    }
}

/// Scores a document by what fraction of the query's distinct tokens it
/// contains. Simple, deterministic, and good enough to let tests check
/// that a reranker is actually being consulted and actually reorders
/// results.
#[derive(Debug, Clone, Copy, Default)]
pub struct OverlapReranker;

#[async_trait]
impl Reranker for OverlapReranker {
    fn id(&self) -> String {
        "overlap".to_string()
    }

    async fn rerank(&self, query: &str, documents: Vec<String>) -> anyhow::Result<Vec<f32>> {
        let query_tokens: HashSet<String> = tokenize(query).into_iter().collect();
        if query_tokens.is_empty() {
            return Ok(vec![0.0; documents.len()]);
        }
        Ok(documents
            .iter()
            .map(|doc| {
                let doc_tokens: HashSet<String> = tokenize(doc).into_iter().collect();
                let overlap = query_tokens.intersection(&doc_tokens).count();
                overlap as f32 / query_tokens.len() as f32
            })
            .collect())
    }
}

/// Wraps [`HashEmbedder`] but reports itself as not ready, for tests that
/// exercise what `hybrid_search` does while a real embedder is still
/// loading (falls back to FTS-only).
#[derive(Debug, Clone)]
pub struct NotReadyEmbedder(pub HashEmbedder);

#[async_trait]
impl Embedder for NotReadyEmbedder {
    fn id(&self) -> String {
        self.0.id()
    }

    fn dim(&self) -> usize {
        self.0.dim()
    }

    async fn embed_passages(&self, texts: Vec<String>) -> anyhow::Result<Vec<Vec<f32>>> {
        self.0.embed_passages(texts).await
    }

    async fn embed_query(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        self.0.embed_query(text).await
    }

    fn is_ready(&self) -> bool {
        false
    }
}

/// Wraps [`OverlapReranker`] but reports itself as not ready, for tests
/// that exercise what `hybrid_search` does while a real reranker is
/// still loading (keeps the RRF order instead).
#[derive(Debug, Clone, Copy, Default)]
pub struct NotReadyReranker;

#[async_trait]
impl Reranker for NotReadyReranker {
    fn id(&self) -> String {
        "not-ready".to_string()
    }

    async fn rerank(&self, query: &str, documents: Vec<String>) -> anyhow::Result<Vec<f32>> {
        OverlapReranker.rerank(query, documents).await
    }

    fn is_ready(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cosine(a: &[f32], b: &[f32]) -> f32 {
        let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
        dot
    }

    #[tokio::test]
    async fn overlapping_texts_are_more_similar_than_unrelated_ones() {
        let embedder = HashEmbedder::new(64);
        let a = embedder
            .embed_query("Katzen sind kleine Raubtiere")
            .await
            .unwrap();
        let b = embedder
            .embed_query("Kleine Katzen jagen gern")
            .await
            .unwrap();
        let c = embedder
            .embed_query("Steuerrecht und Verwaltungsverfahren")
            .await
            .unwrap();

        let sim_ab = cosine(&a, &b);
        let sim_ac = cosine(&a, &c);
        assert!(
            sim_ab > sim_ac,
            "expected related texts to score higher: {sim_ab} vs {sim_ac}"
        );
    }

    #[tokio::test]
    async fn vectors_are_unit_length() {
        let embedder = HashEmbedder::new(32);
        let v = embedder
            .embed_query("irgendein Text mit mehreren Woertern")
            .await
            .unwrap();
        let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5);
    }

    #[tokio::test]
    async fn overlap_reranker_scores_full_overlap_highest() {
        let reranker = OverlapReranker;
        let scores = reranker
            .rerank(
                "hund katze",
                vec![
                    "hund und katze spielen".into(),
                    "nichts passendes hier".into(),
                ],
            )
            .await
            .unwrap();
        assert!(scores[0] > scores[1]);
    }
}
