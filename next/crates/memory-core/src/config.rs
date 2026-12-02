//! Configuration of the memory services, mirroring `config/memory.php`.
//!
//! Every struct deserializes partially: fields a case or a configuration file
//! omits take the committed PHP default. Values that only configure provider
//! calls (embedding, summary and reranking model ids, storage disks) are not
//! part of this crate; the application owns them.

use serde::{Deserialize, Serialize};

/// `memory.chunking`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ChunkingConfig {
    /// Token estimate a chunk may not exceed before the next paragraph starts a new chunk.
    pub max_chunk_size: i64,
    /// Tokens of the previous chunk repeated at the start of the next one.
    pub chunk_overlap: i64,
    /// Text between paragraphs. Must not be empty.
    pub separator: String,
}

impl Default for ChunkingConfig {
    fn default() -> Self {
        Self {
            max_chunk_size: 512,
            chunk_overlap: 64,
            separator: "\n\n".to_owned(),
        }
    }
}

/// `memory.context_windows`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ContextWindowConfig {
    /// Window assumed for models nobody has registered.
    pub default_window: i64,
    /// Smallest window an agent can run with.
    pub hard_minimum: i64,
}

impl Default for ContextWindowConfig {
    fn default() -> Self {
        Self {
            default_window: 32_000,
            hard_minimum: 16_000,
        }
    }
}

/// `memory.budget`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct BudgetConfig {
    /// Share of the effective window at which usage is reported as high.
    pub warning_ratio: f64,
    /// Tokens left free below the effective window before requests are blocked.
    pub blocking_margin_tokens: i64,
}

impl Default for BudgetConfig {
    fn default() -> Self {
        Self {
            warning_ratio: 0.65,
            blocking_margin_tokens: 1_024,
        }
    }
}

/// `memory.search.hybrid_weights`.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct HybridWeights {
    /// Weight of the vector ranks in the fused score.
    pub semantic: f64,
    /// Weight of the keyword ranks in the fused score.
    pub keyword: f64,
}

impl Default for HybridWeights {
    fn default() -> Self {
        Self {
            semantic: 0.7,
            keyword: 0.3,
        }
    }
}

/// `memory.search`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct SearchConfig {
    /// Results returned when the caller does not ask for another count.
    pub default_limit: usize,
    /// Largest result count a caller may ask for.
    pub max_limit: usize,
    /// Weights of vector and keyword ranks in the fused score.
    pub hybrid_weights: HybridWeights,
    /// Lowest cosine similarity a vector hit must have.
    pub min_similarity: f64,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            default_limit: 10,
            max_limit: 50,
            hybrid_weights: HybridWeights::default(),
            min_similarity: 0.5,
        }
    }
}

/// `memory.reranking`. The provider and model are resolved by the application.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct RerankingConfig {
    /// Whether reranking runs at all when a provider is configured.
    pub enabled: bool,
    /// Results kept after reranking when the caller does not ask for another count.
    pub top_k: usize,
}

impl Default for RerankingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            top_k: 10,
        }
    }
}

/// `memory.compaction.circuit_breaker`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct CircuitBreakerConfig {
    /// Failures after which compaction pauses for the cooldown.
    pub after_failures: i64,
    /// Minutes a tripped circuit stays open.
    pub cooldown_minutes: i64,
}

impl Default for CircuitBreakerConfig {
    fn default() -> Self {
        Self {
            after_failures: 3,
            cooldown_minutes: 30,
        }
    }
}

/// `memory.compaction.memory_extraction`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct MemoryExtractionConfig {
    /// Whether durable facts are copied from a summary into the memory log.
    pub enabled: bool,
    /// Most bullets copied into the memory log.
    pub max_items: usize,
}

impl Default for MemoryExtractionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_items: 8,
        }
    }
}

/// `memory.compaction`. The summary model and its token limit stay with the
/// AI runtime that performs the call.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct CompactionConfig {
    /// Whether compaction may run at all.
    pub enabled: bool,
    /// Share of the effective window above which compaction is due.
    pub threshold_ratio: f64,
    /// Tokens of the newest messages kept verbatim.
    pub keep_recent_tokens: i64,
    /// Messages always kept verbatim, however large.
    pub min_keep_messages: i64,
    /// Factor applied to the raw message estimate before thresholds are compared.
    pub safety_margin: f64,
    /// Tokens reserved for the model's reply.
    pub output_reserve: i64,
    /// System prompt size assumed when the prompt is unknown.
    pub system_prompt_fallback_reserve: i64,
    /// Pauses compaction after repeated failures.
    pub circuit_breaker: CircuitBreakerConfig,
    /// Copies durable facts from a summary into the memory log.
    pub memory_extraction: MemoryExtractionConfig,
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_ratio: 0.75,
            keep_recent_tokens: 20_000,
            min_keep_messages: 3,
            safety_margin: 1.2,
            output_reserve: 4_096,
            system_prompt_fallback_reserve: 10_000,
            circuit_breaker: CircuitBreakerConfig::default(),
            memory_extraction: MemoryExtractionConfig::default(),
        }
    }
}

/// `memory.memory_flush`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct MemoryFlushConfig {
    /// Whether the pre-compaction flush may run.
    pub enabled: bool,
    /// Tokens below the compaction threshold where a flush is due.
    pub soft_threshold_tokens: i64,
    /// Flushes allowed per compaction cycle.
    pub max_flushes_per_cycle: i64,
}

impl Default for MemoryFlushConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            soft_threshold_tokens: 4_000,
            max_flushes_per_cycle: 1,
        }
    }
}

/// `memory.pruning`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct PruningConfig {
    /// Whether old read results are replaced on retry.
    pub enabled: bool,
    /// Most recent prunable messages left untouched.
    pub keep_recent_read_results: i64,
    /// Smallest result worth replacing.
    pub min_result_tokens: i64,
    /// Smallest total saving a pruning pass must achieve.
    pub min_total_saved_tokens: i64,
}

impl Default for PruningConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            keep_recent_read_results: 2,
            min_result_tokens: 400,
            min_total_saved_tokens: 1_000,
        }
    }
}

/// `memory.tool_results`. The disk is named for the application; this crate
/// only computes the preview and the path.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ToolResultConfig {
    /// Lines kept in a stored tool result.
    pub max_lines: i64,
    /// Bytes kept in a stored tool result.
    pub max_bytes: i64,
    /// Storage disk the full output goes to.
    pub disk: String,
    /// Path prefix for stored outputs.
    pub path: String,
}

impl Default for ToolResultConfig {
    fn default() -> Self {
        Self {
            max_lines: 2_000,
            max_bytes: 50_000,
            disk: "local".to_owned(),
            path: "agent-tool-results".to_owned(),
        }
    }
}

/// Where agents may use their memory tools; the value of `memory.scope.default`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScopeMode {
    /// Only private channels (`dm` and `external`). The PHP default.
    #[default]
    DmOnly,
    /// Every channel.
    All,
    /// No channel.
    None,
}

impl ScopeMode {
    /// Maps a configuration string as PHP's `MemoryScopeGuard` does: `none`
    /// and `all` are recognised, every other value behaves as `dm_only`.
    pub fn parse(value: &str) -> Self {
        match value {
            "none" => Self::None,
            "all" => Self::All,
            _ => Self::DmOnly,
        }
    }
}

impl std::str::FromStr for ScopeMode {
    type Err = std::convert::Infallible;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Ok(Self::parse(value))
    }
}

/// The whole of `config/memory.php` that the pure services read.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct MemoryConfig {
    /// Chunking.
    pub chunking: ChunkingConfig,
    /// Context windows.
    pub context_windows: ContextWindowConfig,
    /// Context budget.
    pub budget: BudgetConfig,
    /// Search.
    pub search: SearchConfig,
    /// Reranking.
    pub reranking: RerankingConfig,
    /// Memory scope.
    pub scope: ScopeMode,
    /// Conversation compaction.
    pub compaction: CompactionConfig,
    /// Pre-compaction memory flush.
    pub memory_flush: MemoryFlushConfig,
    /// Retry context pruning.
    pub pruning: PruningConfig,
    /// Tool result truncation.
    pub tool_results: ToolResultConfig,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_config_memory_php() {
        let config = MemoryConfig::default();
        assert_eq!(config.chunking.max_chunk_size, 512);
        assert_eq!(config.chunking.chunk_overlap, 64);
        assert_eq!(config.context_windows.default_window, 32_000);
        assert_eq!(config.context_windows.hard_minimum, 16_000);
        assert_eq!(config.memory_flush.soft_threshold_tokens, 4_000);
        assert_eq!(config.compaction.circuit_breaker.cooldown_minutes, 30);
        assert_eq!(config.tool_results.max_bytes, 50_000);
    }

    #[test]
    fn partial_sections_fill_in_defaults() {
        let chunking: ChunkingConfig = serde_json::from_str(r#"{"max_chunk_size": 100}"#).unwrap();
        assert_eq!(chunking.max_chunk_size, 100);
        assert_eq!(chunking.chunk_overlap, 64);
        assert_eq!(chunking.separator, "\n\n");
    }

    #[test]
    fn unknown_scope_values_fall_back_to_dm_only() {
        assert_eq!(ScopeMode::parse("team_only"), ScopeMode::DmOnly);
        assert_eq!(ScopeMode::parse("all"), ScopeMode::All);
        assert_eq!(ScopeMode::parse("none"), ScopeMode::None);
    }
}
