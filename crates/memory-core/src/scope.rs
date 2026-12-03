//! Where agents may use memory tools, ported from `MemoryScopeGuard`.
//!
//! Memory writes can carry sensitive channel context into future prompts. By
//! default memory tools therefore only work in private channels: direct
//! messages and external bridges, where one external conversation maps to one
//! private operational context. Group channels stay free of them unless the
//! configuration widens the scope.

use crate::config::ScopeMode;

/// Whether an agent may use `save_memory`, `recall_memory` and the other
/// memory tools in a channel.
///
/// `channel_type` is the type of the channel the agent is in (`dm`,
/// `external`, `private`, `public`), or `None` when there is no channel or it
/// does not exist. Under [`ScopeMode::All`] and [`ScopeMode::None`] the
/// channel is not looked at, so `None` is fine to pass.
pub fn can_use_memory_tools(scope: ScopeMode, channel_type: Option<&str>) -> bool {
    match scope {
        ScopeMode::None => false,
        ScopeMode::All => true,
        ScopeMode::DmOnly => matches!(channel_type, Some("dm" | "external")),
    }
}

/// The denial the agent reads when the guard blocks a memory tool.
pub fn denial_message(tool_name: &str) -> String {
    format!(
        "Memory tools are not available in group channels. Use {tool_name} in a private (DM) channel instead."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_channels_only_by_default() {
        for channel_type in ["dm", "external"] {
            assert!(can_use_memory_tools(ScopeMode::DmOnly, Some(channel_type)));
        }
        for channel_type in ["public", "private"] {
            assert!(!can_use_memory_tools(ScopeMode::DmOnly, Some(channel_type)));
        }
        assert!(!can_use_memory_tools(ScopeMode::DmOnly, None));
    }

    #[test]
    fn wide_and_closed_scopes_ignore_the_channel() {
        assert!(can_use_memory_tools(ScopeMode::All, Some("public")));
        assert!(can_use_memory_tools(ScopeMode::All, None));
        assert!(!can_use_memory_tools(ScopeMode::None, Some("dm")));
    }
}
