//! Hybrid search scoring, ported from `DocumentIndexingService`.
//!
//! Memory search combines pgvector cosine similarity with PostgreSQL full-text
//! search. The application runs both queries, with their workspace and agent
//! scoping, and passes the two ranked hit lists here. This module fuses them:
//!
//! * vector hits alone are returned as they are, with their raw similarity;
//! * keyword hits alone are normalised so the best hit scores `1.0`, because
//!   raw `ts_rank` values are unbounded and tiny while callers show scores as
//!   a share;
//! * both lists are merged with weighted Reciprocal Rank Fusion and the fused
//!   scores are normalised to `0..=1` the same way.
//!
//! A hit missing from one list gets the requested limit plus one as its rank, so it is
//! penalised but never excluded. Ties keep the vector order.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::config::SearchConfig;

/// Constant of the reciprocal rank fusion. Raw RRF scores are only meaningful
/// for sorting; `60` is the value every stored score was produced with.
pub const RRF_K: i64 = 60;

/// One search hit with its score from the query that produced it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ScoredHit {
    /// Chunk id.
    pub id: String,
    /// Cosine similarity for vector hits, `ts_rank` for keyword hits, or a
    /// normalised `0..=1` score after fusion.
    pub similarity: f64,
}

/// Fuses the two hit lists of one search into the results to return.
///
/// `limit` is the number of results requested. Returns at most `limit` hits.
pub fn fuse(
    vector: Vec<ScoredHit>,
    fts: Vec<ScoredHit>,
    limit: usize,
    config: &SearchConfig,
) -> Vec<ScoredHit> {
    if fts.is_empty() {
        return vector;
    }
    if vector.is_empty() {
        return normalize_scores(fts);
    }
    merge_with_rrf(vector, fts, limit, config)
}

/// Scales similarities so the best hit scores `1.0`, keeping the order.
///
/// Hits with no positive score are returned unchanged.
pub fn normalize_scores(results: Vec<ScoredHit>) -> Vec<ScoredHit> {
    let max_score = results
        .iter()
        .map(|hit| hit.similarity)
        .fold(f64::NEG_INFINITY, f64::max);
    if max_score <= 0.0 {
        return results;
    }
    results
        .into_iter()
        .map(|hit| ScoredHit {
            similarity: hit.similarity / max_score,
            ..hit
        })
        .collect()
}

/// Weighted Reciprocal Rank Fusion of vector and keyword hits.
///
/// A hit's score is `semantic / (k + vector rank + 1)` plus
/// `keyword / (k + keyword rank + 1)`, with zero-based ranks. The result is
/// normalised, sorted by score and cut to `limit`.
pub fn merge_with_rrf(
    vector: Vec<ScoredHit>,
    fts: Vec<ScoredHit>,
    limit: usize,
    config: &SearchConfig,
) -> Vec<ScoredHit> {
    let vector_ranks = ranks(&vector);
    let fts_ranks = ranks(&fts);

    // Vector hits first, then keyword hits that vector search did not find.
    let penalty_rank = limit.saturating_add(1);
    let mut seen: HashSet<&str> = HashSet::new();
    let mut scored: Vec<ScoredHit> = Vec::new();
    for hit in vector.iter().chain(fts.iter()) {
        if !seen.insert(hit.id.as_str()) {
            continue;
        }
        let vector_rank = vector_ranks
            .get(hit.id.as_str())
            .copied()
            .unwrap_or(penalty_rank);
        let fts_rank = fts_ranks
            .get(hit.id.as_str())
            .copied()
            .unwrap_or(penalty_rank);
        scored.push(ScoredHit {
            id: hit.id.clone(),
            similarity: (config.hybrid_weights.semantic
                / (RRF_K as f64 + vector_rank as f64 + 1.0))
                + (config.hybrid_weights.keyword / (RRF_K as f64 + fts_rank as f64 + 1.0)),
        });
    }

    let mut fused = normalize_scores(scored);
    fused.sort_by(|a, b| {
        b.similarity
            .partial_cmp(&a.similarity)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    fused.truncate(limit);
    fused
}

/// Rank of every hit by id. A repeated id keeps its last rank, as the PHP
/// collection did.
fn ranks(hits: &[ScoredHit]) -> HashMap<&str, usize> {
    hits.iter()
        .enumerate()
        .map(|(rank, hit)| (hit.id.as_str(), rank))
        .collect()
}

/// Converts a natural language query to a PostgreSQL `tsquery` expression.
///
/// Words are split on spaces; words longer than one character survive, and
/// lose every character that is not a letter or digit. The remaining words are
/// joined with ` & `. Returns an empty string when nothing is left.
pub fn ts_query(query: &str) -> String {
    crate::php::trim(query)
        .split(' ')
        .filter(|word| word.chars().count() > 1)
        .map(|word| {
            word.bytes()
                .filter(u8::is_ascii_alphanumeric)
                .map(|byte| byte as char)
                .collect::<String>()
        })
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" & ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(pairs: &[(&str, f64)]) -> Vec<ScoredHit> {
        pairs
            .iter()
            .map(|(id, similarity)| ScoredHit {
                id: (*id).to_owned(),
                similarity: *similarity,
            })
            .collect()
    }

    #[test]
    fn keyword_only_results_are_normalised() {
        let results = fuse(
            Vec::new(),
            hits(&[("a", 0.081), ("b", 0.0124)]),
            10,
            &SearchConfig::default(),
        );
        assert_eq!(results[0].similarity, 1.0);
        assert!((results[1].similarity - 0.0124 / 0.081).abs() < 1e-12);
    }

    #[test]
    fn vector_only_results_keep_their_similarity() {
        let results = fuse(
            hits(&[("a", 0.91), ("b", 0.75)]),
            Vec::new(),
            10,
            &SearchConfig::default(),
        );
        assert_eq!(results[1].similarity, 0.75);
    }

    #[test]
    fn fusion_prefers_hits_found_by_both_lists() {
        let results = fuse(
            hits(&[("a", 0.9), ("b", 0.8)]),
            hits(&[("a", 0.1), ("c", 0.05)]),
            10,
            &SearchConfig::default(),
        );
        assert_eq!(results[0].id, "a");
        assert_eq!(results[0].similarity, 1.0);
        assert_eq!(results.len(), 3);
        assert_eq!(results[1].id, "b");
    }

    #[test]
    fn non_positive_keyword_scores_are_left_alone() {
        let results = fuse(
            Vec::new(),
            hits(&[("a", 0.0), ("b", -0.5)]),
            10,
            &SearchConfig::default(),
        );
        assert_eq!(results[1].similarity, -0.5);
    }

    #[test]
    fn tsquery_keeps_alphanumeric_words_longer_than_one_character() {
        assert_eq!(ts_query("  padded  "), "padded");
        assert_eq!(ts_query("hello-world-wide web"), "helloworldwide & web");
        assert_eq!(ts_query("café naïve"), "caf & nave");
        assert_eq!(ts_query("x y"), "");
        assert_eq!(ts_query("and & or"), "and & or");
    }
}
