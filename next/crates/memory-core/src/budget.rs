//! Context budget snapshot, ported from `ContextBudget`.
//!
//! The snapshot turns a raw token estimate into the thresholds the flush,
//! compaction and retry protection compare against. Every threshold derives
//! from the *effective window*: the model's context window minus the system
//! prompt (or a reserve when it is unknown) and the model's reply reserve.
//! Message tokens are inflated by a safety margin before they are compared,
//! because the word-based estimate under-counts real tokenizers.
//!
//! The application resolves provider and model for an agent and estimates the
//! conversation; this module performs no I/O.

use serde::{Deserialize, Serialize};

use crate::{
    config::{CompactionConfig, MemoryConfig, MemoryFlushConfig},
    context_window, tokens,
};

/// Thresholds derived for one agent turn.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ContextSnapshot {
    /// Provider the thresholds apply to.
    pub provider: String,
    /// Model the thresholds apply to.
    pub model: String,
    /// Context window of the model.
    pub context_window: i64,
    /// Tokens reserved for the system prompt.
    pub system_tokens: i64,
    /// Tokens reserved for the model's reply.
    pub output_reserve: i64,
    /// Tokens left for messages: at least one, whatever the reserves are.
    pub effective_window: i64,
    /// Token estimate of the conversation as given.
    pub raw_message_tokens: i64,
    /// `raw_message_tokens` inflated by the safety margin.
    pub adjusted_message_tokens: i64,
    /// The safety margin that was applied.
    pub safety_margin: f64,
    /// Adjusted tokens from which usage is reported as high.
    pub warning_threshold: i64,
    /// Adjusted tokens from which a memory flush is due.
    pub flush_threshold: i64,
    /// Adjusted tokens above which compaction is due.
    pub compaction_threshold: i64,
    /// Adjusted tokens from which requests are blocked.
    pub blocking_threshold: i64,
    /// Share of the effective window still free, as a whole percentage.
    pub percent_left: i64,
    /// `adjusted_message_tokens >= warning_threshold`.
    pub is_above_warning: bool,
    /// `adjusted_message_tokens >= flush_threshold`.
    pub is_above_flush: bool,
    /// `adjusted_message_tokens > compaction_threshold`.
    pub is_above_compaction: bool,
    /// `adjusted_message_tokens >= blocking_threshold`.
    pub is_at_blocking_limit: bool,
}

/// Computes the context budget snapshot for a conversation.
///
/// `system_prompt` is `None` when the prompt is not yet known, in which case
/// the configured fallback reserve stands in for its size. The context window
/// comes from [`context_window::context_window`] with the same catalog and
/// overrides the application uses everywhere.
pub fn snapshot(
    provider: &str,
    model: &str,
    message_tokens: i64,
    system_prompt: Option<&str>,
    catalog: &context_window::ContextCatalog,
    overrides: &[(String, i64)],
    config: &MemoryConfig,
) -> ContextSnapshot {
    let window = context_window::context_window(
        model,
        Some(provider),
        catalog,
        overrides,
        config.context_windows.default_window,
    );
    snapshot_for_window(
        provider,
        model,
        window,
        message_tokens,
        system_prompt,
        config,
    )
}

/// Computes the same thresholds when the runtime already resolved the context window.
///
/// The provider and model identify the snapshot. `window` is the model's total
/// context capacity before reserves. Pass the assembled system prompt, or
/// `None` to use the configured reserve when the prompt is still unknown.
pub fn snapshot_for_window(
    provider: &str,
    model: &str,
    window: i64,
    message_tokens: i64,
    system_prompt: Option<&str>,
    config: &MemoryConfig,
) -> ContextSnapshot {
    let CompactionConfig {
        safety_margin,
        output_reserve,
        system_prompt_fallback_reserve,
        threshold_ratio,
        ..
    } = config.compaction;
    let system_tokens = system_prompt.map_or(system_prompt_fallback_reserve, tokens::estimate);
    // Keep the reserve calculation within representable token counts.
    let effective_window = window
        .saturating_sub(system_tokens)
        .saturating_sub(output_reserve)
        .max(1);
    let adjusted_message_tokens = (message_tokens as f64 * safety_margin).ceil() as i64;
    let warning_threshold = (effective_window as f64 * config.budget.warning_ratio).floor() as i64;
    let compaction_threshold = (effective_window as f64 * threshold_ratio).floor() as i64;
    let MemoryFlushConfig {
        soft_threshold_tokens,
        ..
    } = config.memory_flush;
    let flush_threshold = compaction_threshold
        .saturating_sub(soft_threshold_tokens)
        .max(1);
    let blocking_threshold = compaction_threshold
        .max(effective_window.saturating_sub(config.budget.blocking_margin_tokens));
    let percent_left = php_round(
        (effective_window.saturating_sub(adjusted_message_tokens) as f64 / effective_window as f64)
            * 100.0,
    )
    .max(0.0) as i64;

    ContextSnapshot {
        provider: provider.to_owned(),
        model: model.to_owned(),
        context_window: window,
        system_tokens,
        output_reserve,
        effective_window,
        raw_message_tokens: message_tokens,
        adjusted_message_tokens,
        safety_margin,
        warning_threshold,
        flush_threshold,
        compaction_threshold,
        blocking_threshold,
        percent_left,
        is_above_warning: adjusted_message_tokens >= warning_threshold,
        is_above_flush: adjusted_message_tokens >= flush_threshold,
        is_above_compaction: adjusted_message_tokens > compaction_threshold,
        is_at_blocking_limit: adjusted_message_tokens >= blocking_threshold,
    }
}

/// PHP's `round()`, which the percentage goes through.
fn php_round(value: f64) -> f64 {
    crate::php::round(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_window_leaves_room_for_messages() {
        // 32_000 - 10_000 fallback reserve - 4_096 reply reserve.
        let config = MemoryConfig::default();
        let catalog = context_window::ContextCatalog::default();
        let snapshot = snapshot("ghost", "unknown", 5_000, None, &catalog, &[], &config);
        assert_eq!(snapshot.effective_window, 17_904);
        assert_eq!(snapshot.adjusted_message_tokens, 6_000);
        assert_eq!(snapshot.compaction_threshold, 13_428);
        assert_eq!(snapshot.flush_threshold, 9_428);
        assert_eq!(snapshot.blocking_threshold, 16_880);
        // 11904 of 17904 tokens left: 66.5%, rounded to 66 by PHP.
        assert_eq!(snapshot.percent_left, 66);
        assert!(!snapshot.is_above_flush);
    }

    #[test]
    fn tiny_windows_keep_one_token() {
        let config = MemoryConfig::default();
        let mut catalog = context_window::ContextCatalog::default();
        catalog.providers.push(context_window::ProviderWindows {
            id: "tiny".into(),
            aliases: vec![],
            default_context_window: 5_000,
            models: vec![],
        });
        let snapshot = snapshot("tiny", "m", 100, None, &catalog, &[], &config);
        assert_eq!(snapshot.effective_window, 1);
        assert_eq!(snapshot.compaction_threshold, 0);
        assert_eq!(snapshot.flush_threshold, 1);
        assert!(snapshot.is_above_compaction);
        assert_eq!(snapshot.percent_left, 0);
    }
}
