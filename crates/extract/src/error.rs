//! Why an extraction failed.
//!
//! Two levels, because they fail on two sides of the sandbox boundary.
//!
//! [`DocumentError`] is about the document itself: unsupported, encrypted, malformed, or
//! an archive or output that exceeds a cap. It is produced inside the child and travels
//! across the pipe as JSON, so it must stay plain data.
//!
//! [`ExtractError`] is what a caller sees: a document error, a sandbox failure (budget
//! exhausted, crash, worker missing) or a protocol failure. Sandbox failures are never
//! the document's structure at fault in the same way; the app maps them differently (a
//! larger budget, a retry, an operator alert).

use opencompany_sandbox::SandboxError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// The document could not be projected into text. Plain data: it crosses the sandbox
/// boundary as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[serde(rename_all = "snake_case")]
pub enum DocumentError {
    /// The bytes are not a format this crate projects, or not the kind claimed.
    #[error("unsupported document: {reason}")]
    Unsupported {
        /// What was recognised instead, phrased for a person.
        reason: String,
    },
    /// The file is password-protected and no password was supplied.
    #[error("the document is password-protected")]
    Encrypted,
    /// The structure is broken or uses a construct the parser rejected.
    #[error("the document is malformed: {detail}")]
    Malformed {
        /// The parser's own description.
        detail: String,
    },
    /// More entries than the archive cap allows.
    #[error("the archive has {count} entries, more than the allowed {limit}")]
    TooManyEntries {
        /// Entries present.
        count: usize,
        /// The cap.
        limit: usize,
    },
    /// One entry expands beyond what the archive may hold.
    #[error("archive entry `{entry}` expands beyond the allowed {limit} bytes")]
    EntryTooLarge {
        /// Entry name as stored in the archive.
        entry: String,
        /// The cap in bytes.
        limit: u64,
    },
    /// The archive expands beyond its total budget once earlier entries are counted.
    #[error("the archive expands beyond the allowed {limit} bytes in total")]
    ArchiveTooLarge {
        /// The cap in bytes.
        limit: u64,
    },
    /// An entry compresses better than the ratio cap allows.
    #[error("archive entry `{entry}` compresses {ratio}:1, above the allowed {limit}:1")]
    CompressionRatio {
        /// Entry name as stored in the archive.
        entry: String,
        /// Observed ratio, rounded down.
        ratio: u64,
        /// The cap.
        limit: u64,
    },
    /// The projection is larger than `Limits::max_output_bytes`.
    #[error("the extracted text is larger than the output cap of {limit} bytes")]
    OutputTooLarge {
        /// The cap in bytes.
        limit: u64,
    },
    /// A parser unwound with a Rust panic. The message names the bug; the input is
    /// merely the trigger.
    #[error("the parser panicked: {message}")]
    ParserPanicked {
        /// Panic text with its source location, truncated.
        message: String,
    },
}

/// Turns a parser failure into [`DocumentError::Malformed`] with a bounded message.
/// Parser messages can quote file content; they are kept short enough for an error
/// frame whatever the file holds.
pub(crate) fn malformed(what: &str, error: &dyn std::fmt::Display) -> DocumentError {
    let mut detail: String = error.to_string().chars().take(512).collect();
    if detail.is_empty() {
        detail = "no detail from the parser".into();
    }
    DocumentError::Malformed {
        detail: format!("{what}: {detail}"),
    }
}

/// Everything that can go wrong for a caller of [`crate::Extractor::extract`].
#[derive(Debug, Error)]
pub enum ExtractError {
    /// The document could not be projected.
    #[error(transparent)]
    Document(#[from] DocumentError),
    /// The sandboxed run failed: a budget was exhausted, the child crashed, or the
    /// worker could not run. `SandboxError::is_budget` tells retryable cases apart.
    #[error("document extraction failed in the sandbox: {0}")]
    Sandbox(SandboxError),
    /// The worker answered with something that is not an extraction.
    #[error("the sandbox worker returned something that is not an extraction: {detail}")]
    Protocol {
        /// What came back instead.
        detail: String,
    },
}

impl ExtractError {
    /// Whether a larger limit would let the same document through: output or archive
    /// caps, CPU, memory or wall-clock budgets.
    pub fn is_budget(&self) -> bool {
        match self {
            Self::Document(error) => matches!(
                error,
                DocumentError::TooManyEntries { .. }
                    | DocumentError::EntryTooLarge { .. }
                    | DocumentError::ArchiveTooLarge { .. }
                    | DocumentError::CompressionRatio { .. }
                    | DocumentError::OutputTooLarge { .. }
            ),
            Self::Sandbox(error) => error.is_budget(),
            Self::Protocol { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The document error crosses the sandbox pipe as JSON and must come back identical.
    #[test]
    fn document_errors_round_trip_through_json() {
        for error in [
            DocumentError::Unsupported {
                reason: "not an Office document".into(),
            },
            DocumentError::Encrypted,
            DocumentError::Malformed {
                detail: "bad xref".into(),
            },
            DocumentError::TooManyEntries { count: 3, limit: 2 },
            DocumentError::EntryTooLarge {
                entry: "a.xml".into(),
                limit: 10,
            },
            DocumentError::ArchiveTooLarge { limit: 10 },
            DocumentError::CompressionRatio {
                entry: "a.xml".into(),
                ratio: 2000,
                limit: 1000,
            },
            DocumentError::OutputTooLarge { limit: 10 },
            DocumentError::ParserPanicked {
                message: "boom".into(),
            },
        ] {
            let json = serde_json::to_string(&error).unwrap();
            assert_eq!(serde_json::from_str::<DocumentError>(&json).unwrap(), error);
            assert!(!error.to_string().is_empty());
        }
    }

    #[test]
    fn only_cap_and_budget_errors_count_as_budget() {
        let budget = ExtractError::Document(DocumentError::OutputTooLarge { limit: 1 });
        assert!(budget.is_budget());
        let fixed = ExtractError::Document(DocumentError::Encrypted);
        assert!(!fixed.is_budget());
        assert!(ExtractError::Sandbox(SandboxError::CpuLimit).is_budget());
        assert!(
            !ExtractError::Sandbox(SandboxError::CpuLimit)
                .to_string()
                .is_empty()
        );
    }
}
