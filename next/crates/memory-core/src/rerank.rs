//! Reranking of search hits, ported from the ordering parts of
//! `RerankingService`.
//!
//! Reranking re-scores the hybrid search hits for the query. OpenCompany's
//! pointwise rerankers (the Ollama prompt and the model-based one) judge each
//! document on its own with a yes/no prompt; the judgement becomes a score and
//! the documents are re-sorted. Native rerank providers return their own
//! ranking, which needs nothing from this module.
//!
//! Whenever reranking cannot run (disabled, provider unavailable, resolution
//! failed), results degrade to the hybrid order through [`pass_through`], so
//! callers never need conditional logic.
//!
//! Provider routing, connectivity probes and model calls belong to the
//! application.

use serde::{Deserialize, Serialize};

/// A document with its relevance score and its position in the input.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct RankedDocument {
    /// Zero-based position of the document in the input list.
    pub index: usize,
    /// The document text.
    pub document: String,
    /// Relevance score. `0.0`, `0.5` or `1.0` for pointwise judgements;
    /// synthetic descending scores for [`pass_through`].
    pub score: f64,
}

/// The system prompt of the pointwise judgement.
pub const POINTWISE_SYSTEM_PROMPT: &str = "Judge whether the Document meets the requirements based on the Query and the Instruct provided. Note that the answer can only be \"yes\" or \"no\".";

/// The score of a document the judge could not answer about.
pub const ERROR_SCORE: f64 = 0.5;

/// Returns the documents in their original order with synthetic descending
/// scores, one hundredth apart. This is the hybrid-search order reranking
/// degrades to.
pub fn pass_through(documents: &[String]) -> Vec<RankedDocument> {
    documents
        .iter()
        .enumerate()
        .map(|(index, document)| RankedDocument {
            index,
            document: document.clone(),
            score: 1.0 - (index as f64 * 0.01),
        })
        .collect()
}

/// The user message of the pointwise judgement for one document.
pub fn pointwise_user_message(query: &str, document: &str) -> String {
    format!(
        "<Instruct>: Given a web search query, retrieve relevant passages that answer the query\n<Query>: {query}\n<Document>: {document}"
    )
}

/// Turns a judge's answer into a score: a `yes` scores `1.0`, a `no` `0.0`,
/// anything else `0.5`. The comparison is case-insensitive and ignores
/// surrounding whitespace, so `Yes, it does` counts as `yes`.
pub fn score_judgement(answer: &str) -> f64 {
    let answer = crate::php::to_lower_ascii(crate::php::trim(answer));
    if answer.starts_with("yes") {
        1.0
    } else if answer.starts_with("no") {
        0.0
    } else {
        ERROR_SCORE
    }
}

/// Pointwise reranking: judges every document, sorts by score and keeps the
/// best `top_k`.
///
/// `judge` receives the document's position and the user message built from
/// the query and the document, and returns the model's answer. `None` stands
/// for a failed call and scores [`ERROR_SCORE`].
pub fn pointwise_rerank(
    query: &str,
    documents: &[String],
    top_k: usize,
    mut judge: impl FnMut(usize, &str) -> Option<String>,
) -> Vec<RankedDocument> {
    let scored = documents
        .iter()
        .enumerate()
        .map(|(index, document)| RankedDocument {
            index,
            document: document.clone(),
            score: judge(index, &pointwise_user_message(query, document))
                .map_or(ERROR_SCORE, |answer| score_judgement(&answer)),
        })
        .collect();
    order_by_score(scored, top_k)
}

/// Sorts by score, descending, keeping the input order for equal scores, and
/// keeps the first `top_k` documents.
pub fn order_by_score(mut scored: Vec<RankedDocument>, top_k: usize) -> Vec<RankedDocument> {
    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.index.cmp(&b.index))
    });
    scored.truncate(top_k);
    scored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pass_through_keeps_the_hybrid_order() {
        let ranked = pass_through(&["a".to_owned(), "b".to_owned(), "c".to_owned()]);
        assert_eq!(
            ranked.iter().map(|doc| doc.index).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert_eq!(ranked[2].score, 0.98);
    }

    #[test]
    fn answers_score_yes_no_or_half() {
        assert_eq!(score_judgement(" yes."), 1.0);
        assert_eq!(score_judgement("No!"), 0.0);
        assert_eq!(score_judgement("Perhaps"), 0.5);
        assert_eq!(score_judgement(""), 0.5);
    }

    #[test]
    fn pointwise_reranking_sorts_by_score_then_input_order_and_cuts() {
        let documents = ["a", "b", "c", "d"].map(str::to_owned);
        let ranked = pointwise_rerank("query", &documents, 3, |index, message| {
            assert!(message.contains("<Query>: query\n<Document>: "));
            match index {
                0 => Some("no".into()),
                1 => Some("yes".into()),
                2 => None,
                3 => Some("YES".into()),
                _ => None,
            }
        });
        assert_eq!(
            ranked.iter().map(|doc| doc.index).collect::<Vec<_>>(),
            [1, 3, 2]
        );
        assert_eq!(ranked[2].score, ERROR_SCORE);
        assert!(pointwise_rerank("query", &documents, 0, |_, _| Some("yes".into())).is_empty());
    }
}
