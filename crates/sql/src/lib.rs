//! Read-only SQL over data explicitly authorized by the caller.
//!
//! The application supplies owned Arrow batches, batch streams, or file bytes.
//! This crate never opens VFS paths, looks up permissions, or accepts host
//! credentials. A fresh, isolated DataFusion session executes each query.

mod engine;
mod output;
mod source;

pub use datafusion::arrow;
pub use engine::{execute, execute_in_worker, referenced_tables};
pub use output::{Format, Output, QueryResult, Truncation};
pub use source::{FileFormat, Source, quote_identifier, table_name_for_path};

use std::time::Duration;

/// Per-query ceilings. Tier-specific values and concurrent query admission belong
/// to the caller. The memory ceiling covers DataFusion's pool and accounted
/// input/output buffers.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Total registered encoded file bytes and Arrow input batch bytes.
    pub max_input_bytes: usize,
    /// Memory available to query operators and tracked buffers. Spilling is disabled.
    pub memory_bytes: usize,
    /// Elapsed time budget, including source ingestion, planning and execution.
    pub timeout: Duration,
    /// Maximum returned rows. The engine reads at most one extra result to detect truncation.
    pub max_rows: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 32 * 1024 * 1024,
            memory_bytes: 128 * 1024 * 1024,
            timeout: Duration::from_secs(10),
            max_rows: 10_000,
        }
    }
}

/// A query or rendering failure. Limits have stable variants for host adapters.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Only a single read-only query is accepted.
    #[error("expected one read-only SQL query over registered tables")]
    ReadOnly,
    /// The SQL text is larger or more complex than the parser ceiling.
    #[error("SQL text exceeds the parser size or token limit")]
    QuerySize,
    /// At least one query limit cannot be applied.
    #[error("invalid SQL query limits")]
    InvalidLimits,
    /// The query exceeded its input budget.
    #[error("SQL input exceeded the {max_bytes}-byte limit")]
    InputLimit {
        /// Configured input ceiling.
        max_bytes: usize,
    },
    /// A query allocation could not be reserved.
    #[error("SQL query exceeded the {max_bytes}-byte memory limit")]
    MemoryLimit {
        /// Configured pool capacity.
        max_bytes: usize,
    },
    /// The deadline elapsed before completion.
    #[error("SQL query timed out")]
    Timeout,
    /// A source was malformed or could not be registered.
    #[error("invalid SQL source {name:?}: {reason}")]
    Source {
        /// Registered source name.
        name: String,
        /// Diagnostic without embedded source contents.
        reason: &'static str,
    },
    /// DataFusion could not parse, plan or execute the query.
    #[error("SQL query failed: {0}")]
    Query(#[source] datafusion::error::DataFusionError),
    /// The runtime worker failed unexpectedly.
    #[error("SQL query worker failed")]
    Worker,
    /// The result contains a value the selected renderer cannot encode.
    #[error("could not render SQL result")]
    Render,
    /// The byte budget could not hold even the result header.
    #[error("SQL output header exceeds the {max_bytes}-byte limit")]
    OutputLimit {
        /// Configured presentation ceiling.
        max_bytes: usize,
    },
}
