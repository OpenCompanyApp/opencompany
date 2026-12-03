//! # `memory-core`: OpenCompany's memory, context budget and retrieval logic
//!
//! A framework-free port of the pure parts of `app/Services/Memory`. The
//! crate decides and computes; the application owns everything with side
//! effects. Nothing here performs I/O, reads a clock or knows a model id.
//!
//! ```
//! use memory_core::{MemoryConfig, chunking, tokens};
//!
//! let config = MemoryConfig::default();
//! let chunks = chunking::chunk("# Notes\n\nFirst paragraph.\n\nSecond paragraph.", &config.chunking)?;
//! assert_eq!(chunks, ["# Notes\n\nFirst paragraph.\n\nSecond paragraph."]);
//! assert_eq!(tokens::estimate("hello world"), 3);
//! # Ok::<(), chunking::ChunkingError>(())
//! ```
//!
//! ## What lives here
//!
//! | Module | Ports | Needs from the application |
//! |---|---|---|
//! | [`tokens`] | `TokenEstimator` | nothing |
//! | [`chunking`] | `ChunkingService` | nothing |
//! | [`context_window`] | `ModelContextRegistry` | the AI catalog's context windows and admin overrides |
//! | [`budget`] | `ContextBudget` | provider, model, token estimate, system prompt |
//! | [`messages`] | `ToolResultMessage`, `ToolResult` | the tool registry's tool types |
//! | [`pruning`] | `ContextPruner` | a transcript |
//! | [`dedup`] | `ToolResultDeduplicator` | a transcript |
//! | [`truncation`] | `OutputTruncator` | storing the full output |
//! | [`prompt_frame`] | `PromptFrameBuilder` | nothing |
//! | [`scope`] | `MemoryScopeGuard` | the channel type |
//! | [`compaction`] | `ConversationCompactionService` | database rows, the model call, the memory log |
//! | [`flush`] | `MemoryFlushService` | the agent run |
//! | [`search`] | `DocumentIndexingService` | the vector and keyword queries |
//! | [`rerank`] | `RerankingService` | provider routing and the model call |
//! | [`php`] | PHP built-ins | nothing |
//!
//! ## Conformance
//!
//! Every module reproduces the vectors in `tests/conformance/memory/`, which
//! the PHP services recorded. [`php`] exists as a public module because those
//! vectors pin the PHP built-ins the services depend on, and other ports of
//! PHP code need the very same results.
//!
//! ## Numbers
//!
//! Token counts and context windows are PHP integers, kept as `i64`, and the
//! arithmetic follows PHP's floating point exactly where PHP uses floats.
//! Scores are compared exactly; the conformance runner allows `1e-12` for
//! the round trip through JSON.

pub mod budget;
pub mod chunking;
pub mod compaction;
pub mod config;
pub mod context_window;
pub mod dedup;
pub mod flush;
pub mod messages;
pub mod php;
pub mod prompt_frame;
pub mod pruning;
pub mod rerank;
pub mod scope;
pub mod search;
pub mod tokens;
pub mod truncation;

pub use config::MemoryConfig;
