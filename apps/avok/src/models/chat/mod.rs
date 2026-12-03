//! Workspace-scoped chat persistence. Domain callers authorize the conversation
//! before loading children or opening a mutation transaction.

mod channels;
pub(crate) use channels::remove_direct_pairs;
mod fixtures;
mod messages;
pub(crate) use messages::{latest_transcript_timestamp, transcript_messages};
mod status;

pub use channels::{
    Channel, ChannelKind, ChannelMember, ChannelRole, DirectMessage, channel, channel_candidates,
    direct_message, drop_member, insert_channel, insert_dm, insert_member, mark_read, members,
    membership, touch_channel,
};
pub(crate) use fixtures::seed_browser_history;
pub use messages::{
    Attachment, Message, MessagePage, NewMessage, Reaction, attachment, attachments,
    claim_attachment, drop_reaction, edit_message, has_other_dm_authors, history, insert_message,
    insert_reaction, latest_message, message, message_for_run, reaction, reaction_by_emoji,
    reactions, search, set_pin, stage_attachment, thread_exists, trash_message, unread_count,
};

pub use status::{
    StatusCounts, current_task_title, latest_response_task, message_count, status_counts,
};

use std::future::Future;

use super::workspace_scope::WorkspaceScope;

/// Compose a scoped write and its event append as one transaction.
pub fn transaction<'a, T, F>(
    operation: impl FnOnce() -> F + Send + 'a,
) -> impl Future<Output = laravel::Result<T>> + Send + 'a
where
    T: Send + 'a,
    F: Future<Output = laravel::Result<T>> + Send + 'a,
{
    // Construct the composed future inside the transaction. Passing that whole
    // state across successive async wrappers exhausts the debug executor stack.
    WorkspaceScope::transaction(move || Box::pin(operation()))
}

/// Serialize a conversation's mutations before reloading membership or children.
/// Call inside a transaction. The lock is scoped to the authorized workspace.
pub async fn lock_channel(scope: &WorkspaceScope, id: &str) -> laravel::Result<Option<Channel>> {
    WorkspaceScope::lock::<Channel>(scope, id.to_owned()).await
}

/// Serialize find-or-create of a direct conversation inside a transaction.
pub async fn lock_dm_creation(scope: &WorkspaceScope) -> laravel::Result<()> {
    WorkspaceScope::serialize_workspace(scope, "chat-dm").await
}
