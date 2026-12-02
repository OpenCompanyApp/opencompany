//! Splitting documents into overlapping chunks, ported from `ChunkingService`.
//!
//! Chunks are built from whole paragraphs: a paragraph is never split, even
//! when it is larger than the chunk size on its own. When adding a paragraph
//! would exceed [`ChunkingConfig::max_chunk_size`], the current chunk is
//! closed and the next one starts with the tail of the previous chunk.
//!
//! A non-positive overlap starts the next chunk at the new paragraph.

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{config::ChunkingConfig, php};

/// The parts of an index row derived from the chunk text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IndexedChunk {
    /// Zero-based index in document order.
    pub chunk_index: usize,
    /// Original text within the selected paragraph boundaries.
    pub content: String,
    /// Lowercase hex SHA-256 of the UTF-8 content, used for embedding reuse.
    pub content_hash: String,
}

/// Splits a document and derives its chunk indexes and content hashes.
///
/// The caller supplies document-level metadata, including title, timestamps,
/// workspace and collection, and owns embedding and persistence.
pub fn indexed_chunks(
    text: &str,
    config: &ChunkingConfig,
) -> Result<Vec<IndexedChunk>, ChunkingError> {
    Ok(chunk(text, config)?
        .into_iter()
        .enumerate()
        .map(|(chunk_index, content)| IndexedChunk {
            chunk_index,
            content_hash: Sha256::digest(content.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            content,
        })
        .collect())
}

/// Why a document could not be chunked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChunkingError {
    /// The configured separator is empty; PHP raises for it as well.
    EmptySeparator,
}

impl std::fmt::Display for ChunkingError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptySeparator => out.write_str("the chunking separator must not be empty"),
        }
    }
}

impl std::error::Error for ChunkingError {}

/// Splits text into overlapping chunks of whole paragraphs.
///
/// Blank or whitespace-only text yields no chunks. Paragraphs that are blank
/// after trimming are dropped, which also removes repeated separators.
pub fn chunk(text: &str, config: &ChunkingConfig) -> Result<Vec<String>, ChunkingError> {
    let separator = config.separator.as_str();
    if separator.is_empty() {
        return Err(ChunkingError::EmptySeparator);
    }
    if php::trim(text).is_empty() {
        return Ok(Vec::new());
    }
    let overlap_tokens = config.chunk_overlap;
    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut has_current = false;

    for paragraph in text
        .split(separator)
        .filter(|part| !php::trim(part).is_empty())
    {
        if has_current {
            // The candidate is `current + separator + paragraph`; counting
            // over the three pieces avoids building it.
            let candidate_tokens = (php::count_words([
                current.as_bytes(),
                separator.as_bytes(),
                paragraph.as_bytes(),
            ]) as f64
                * 1.3)
                .ceil() as i64;
            if candidate_tokens > config.max_chunk_size {
                chunks.push(php::trim(&current).to_owned());
                if overlap_tokens > 0 {
                    current = take_trailing(&current, overlap_tokens);
                    current.push_str(separator);
                } else {
                    current.clear();
                }
                current.push_str(paragraph);
                continue;
            }
            current.push_str(separator);
        }
        current.push_str(paragraph);
        has_current = true;
    }

    if has_current && !php::trim(&current).is_empty() {
        chunks.push(php::trim(&current).to_owned());
    }
    Ok(chunks)
}

/// The last `token_count` tokens of a chunk, measured in space-separated
/// pieces as PHP does: `ceil(token_count / 1.3)` pieces from the end.
fn take_trailing(text: &str, token_count: i64) -> String {
    let piece_count = (token_count as f64 / 1.3).ceil() as usize;
    let start = text
        .rmatch_indices(' ')
        .nth(piece_count - 1)
        .map_or(0, |(position, _)| position + 1);
    text[start..].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk_with(text: &str, max_chunk_size: i64, chunk_overlap: i64) -> Vec<String> {
        let config = ChunkingConfig {
            max_chunk_size,
            chunk_overlap,
            ..ChunkingConfig::default()
        };
        chunk(text, &config).unwrap()
    }

    #[test]
    fn blank_text_has_no_chunks() {
        assert!(chunk_with("", 512, 64).is_empty());
        assert!(chunk_with(" \n\n\t ", 512, 64).is_empty());
    }

    #[test]
    fn blank_paragraphs_are_dropped_and_chunks_are_trimmed() {
        let chunks = chunk_with("\n\n first \n\n\n\n\nsecond  \n\n", 512, 64);
        // Only blank paragraphs are dropped; the chunk is trimmed at its ends.
        assert_eq!(chunks, ["first \n\n\nsecond"]);
    }

    #[test]
    fn an_oversized_paragraph_is_never_split() {
        let long = "word ".repeat(1000);
        assert_eq!(chunk_with(&long, 10, 2), [long.trim_end()]);
    }

    #[test]
    fn chunks_overlap_by_the_configured_tail() {
        // Eight words per paragraph, eleven tokens each: two paragraphs exceed
        // twenty tokens, so every paragraph after the first starts a chunk
        // that carries the overlap of the previous one.
        let text = "one two three four five six seven eight\n\ntwo two three four five six seven eight\n\nthree two three four five six seven eight";
        let chunks = chunk_with(text, 20, 5);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0], "one two three four five six seven eight");
        // ceil(5 / 1.3) = four words of overlap.
        assert!(chunks[1].starts_with("five six seven eight\n\ntwo two"));
        assert!(chunks[2].starts_with("five six seven eight\n\nthree"));
    }

    #[test]
    fn empty_separator_is_an_error() {
        let config = ChunkingConfig {
            separator: String::new(),
            ..ChunkingConfig::default()
        };
        assert_eq!(chunk("text", &config), Err(ChunkingError::EmptySeparator));
    }
}
