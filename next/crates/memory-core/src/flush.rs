//! Pre-compaction memory flush, ported from the decision part of
//! `MemoryFlushService`.
//!
//! A flush gives the agent one silent turn to save durable memories before
//! compaction summarizes older messages away. The model's text is discarded;
//! only its memory tool calls matter. A flush is due in the *soft zone*: close
//! to the compaction threshold but not yet past it, and at most
//! `max_flushes_per_cycle` times per compaction cycle, so a conversation that
//! hovers near the threshold does not keep spending model calls.

use crate::budget::ContextSnapshot;
use crate::config::MemoryFlushConfig;

/// The prompt of a silent memory flush. The model is told to save what
/// matters and to answer `[FLUSH_COMPLETE]` when nothing does.
pub const FLUSH_PROMPT: &str = "Pre-compaction memory flush. Your conversation context is about to be compacted (older messages will be summarized and compressed).\n\nReview the conversation for durable context worth preserving. Use save_memory (target: \"log\") to save important observations, decisions, preferences, or learnings to your daily log before they are compressed.\n\nOnly save to target: \"core\" if you discovered truly high-value permanent facts (user preferences, key decisions) that should always be in your system prompt.\n\nIf nothing needs saving, respond with exactly: [FLUSH_COMPLETE]";

/// Whether a memory flush is due for a conversation.
///
/// `flush_count` is the flush counter of the stored summary, `None` when the
/// agent has no summary record yet. `snapshot` is `None` when the budget
/// could not be computed, which means "not due".
pub fn should_flush(
    enabled: bool,
    flush_count: Option<i64>,
    snapshot: Option<&ContextSnapshot>,
    config: &MemoryFlushConfig,
) -> bool {
    // Limit flushes per compaction cycle. Without this guard, a long-running
    // conversation hovering near the threshold could repeatedly spend model
    // calls trying to save the same memories.
    if !enabled || flush_count.is_some_and(|count| count >= config.max_flushes_per_cycle) {
        return false;
    }
    snapshot.is_some_and(|snapshot| snapshot.is_above_flush && !snapshot.is_above_compaction)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(adjusted: i64, flush: i64, compaction: i64) -> ContextSnapshot {
        ContextSnapshot {
            provider: String::new(),
            model: String::new(),
            context_window: 0,
            system_tokens: 0,
            output_reserve: 0,
            effective_window: 1,
            raw_message_tokens: adjusted,
            adjusted_message_tokens: adjusted,
            safety_margin: 1.0,
            warning_threshold: 0,
            flush_threshold: flush,
            compaction_threshold: compaction,
            blocking_threshold: 0,
            percent_left: 0,
            is_above_warning: false,
            is_above_flush: adjusted >= flush,
            is_above_compaction: adjusted > compaction,
            is_at_blocking_limit: false,
        }
    }

    #[test]
    fn only_the_soft_zone_flushes_once_per_cycle() {
        let config = MemoryFlushConfig::default();
        assert!(should_flush(
            true,
            None,
            Some(&snapshot(10, 5, 20)),
            &config
        ));
        assert!(!should_flush(
            true,
            None,
            Some(&snapshot(10, 15, 20)),
            &config
        ));
        assert!(!should_flush(
            true,
            None,
            Some(&snapshot(10, 5, 8)),
            &config
        ));
        assert!(!should_flush(
            true,
            Some(1),
            Some(&snapshot(10, 5, 20)),
            &config
        ));
        assert!(!should_flush(
            false,
            None,
            Some(&snapshot(10, 5, 20)),
            &config
        ));
        assert!(!should_flush(true, None, None, &config));
    }
}
