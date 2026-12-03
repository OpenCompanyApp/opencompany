//! Batch consecutive private text before scheduling any model turn.

use opencompany_channels::{ConversationKind, Event, EventKind};

/// Conversation address and sender must both match. Replies, media, bots and
/// commands are independent intents and never enter an existing text batch.
pub fn key(event: &Event) -> Option<String> {
    let actor = event
        .actor
        .as_ref()
        .filter(|actor| !actor.is_chat && !actor.is_bot)?;
    let to = event
        .destination
        .as_ref()
        .filter(|to| to.kind == ConversationKind::Direct)?;
    let EventKind::Message { message } = &event.kind else {
        return None;
    };
    if message.text.trim().is_empty()
        || message.text.starts_with('/')
        || message.reply_to.is_some()
        || !message.files.is_empty()
        || message.media_group.is_some()
    {
        return None;
    }
    serde_json::to_string(&(&to.channel, &to.thread, &actor.id)).ok()
}
