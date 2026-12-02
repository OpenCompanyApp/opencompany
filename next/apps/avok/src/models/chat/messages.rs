//! Message history, reactions and File-backed attachment references.

use laravel::{
    model::{Column, model},
    pagination::CursorPaginator,
    str::Uuid,
    time::Timestamp,
};

use super::channels::{Channel, ChannelMember};
use crate::models::{
    files,
    workspace_scope::{
        Direct, OwnedThrough, ScopedChanges, ScopedModel, ScopedQuery, Through, WorkspaceOwned,
        WorkspaceScope,
    },
};

/// A chat message. Denormalized workspace ownership is constrained to its channel
/// by a composite foreign key, and permits reactions to inherit its scope.
#[model(table = "messages")]
pub struct Message {
    pub id: String,
    pub workspace_id: Uuid,
    pub channel_id: String,
    pub author_id: String,
    pub content: String,
    pub reply_to_id: Option<String>,
    pub timestamp: Timestamp,
    pub edited_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
    pub deleted_by: Option<String>,
    pub is_pinned: bool,
    pub pinned_by_id: Option<String>,
    pub pinned_at: Option<Timestamp>,
    pub is_approval_request: bool,
    pub approval_request_id: Option<String>,
    pub agent_run_id: Option<Uuid>,
    pub created_at: Timestamp,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for Message {
    type Owner = Direct;
}

impl WorkspaceOwned for Message {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// An emoji reaction inherits its parent message's workspace.
#[model(table = "message_reactions")]
pub struct Reaction {
    pub id: String,
    pub message_id: String,
    pub user_id: String,
    pub emoji: String,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for Reaction {
    type Owner = Through<Message>;
}

impl OwnedThrough<Message> for Reaction {
    const PARENT_KEY: Column<Self, String> = Self::message_id;
}

/// A staged or published chat reference to an existing Files record. All
/// foreign keys are workspace-consistent, including the final message claim.
#[model(table = "chat_attachments")]
pub struct Attachment {
    pub id: String,
    pub workspace_id: Uuid,
    pub channel_id: String,
    pub file_id: String,
    pub message_id: Option<String>,
}

impl ScopedModel for Attachment {
    type Owner = Direct;
}

impl WorkspaceOwned for Attachment {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Data supplied after post authorization and within the channel transaction.
pub struct NewMessage<'a> {
    pub author_id: &'a str,
    pub content: &'a str,
    pub reply_to_id: Option<&'a str>,
    pub run_id: Option<Uuid>,
    pub approval_id: Option<&'a str>,
    pub now: Timestamp,
}

/// Optional thread, pin and anchor filters for message history. The caller
/// resolves the anchors within the same authorized channel.
#[derive(Default)]
pub struct MessagePage<'a> {
    pub reply_to: Option<&'a str>,
    pub pinned: Option<bool>,
    pub before: Option<&'a Message>,
    pub after: Option<&'a Message>,
}

/// Resolve a live message inside the specified channel and workspace.
pub async fn message(
    scope: &WorkspaceScope,
    channel_id: &str,
    id: &str,
) -> laravel::Result<Option<Message>> {
    live_messages(scope)
        .filter(Message::channel_id.eq(channel_id) & Message::id.eq(id))
        .first()
        .await
}

/// Look up a stored runtime reply within the same conversation and author.
pub async fn message_for_run(
    scope: &WorkspaceScope,
    channel_id: &str,
    author_id: &str,
    run_id: Uuid,
) -> laravel::Result<Option<Message>> {
    // A trashed final response still consumes its run's delivery slot.
    scope
        .query::<Message>()
        .filter(Message::channel_id.eq(channel_id) & Message::author_id.eq(author_id))
        .filter(Message::agent_run_id.eq(run_id))
        .first()
        .await
}

/// Load the latest live message in a readable channel for its list preview.
pub async fn latest_message(
    scope: &WorkspaceScope,
    channel_id: &str,
) -> laravel::Result<Option<Message>> {
    live_messages(scope)
        .filter(Message::channel_id.eq(channel_id))
        .order_by(Message::created_at.desc())
        .order_by(Message::id.desc())
        .first()
        .await
}

/// A trashed root remains a stable anchor for its already-visible replies.
pub async fn thread_exists(
    scope: &WorkspaceScope,
    channel_id: &str,
    id: &str,
) -> laravel::Result<bool> {
    scope
        .query::<Message>()
        .filter(Message::channel_id.eq(channel_id) & Message::id.eq(id))
        .exists()
        .await
}

/// Detect historical authors that make a DM orphan ambiguous to repair.
pub async fn has_other_dm_authors(
    scope: &WorkspaceScope,
    channel_id: &str,
    first: &str,
    second: &str,
) -> laravel::Result<bool> {
    scope
        .query::<Message>()
        .filter(
            Message::channel_id.eq(channel_id)
                & Message::author_id.ne(first)
                & Message::author_id.ne(second),
        )
        .exists()
        .await
}

/// Insert a message with an optional reply to a live message in the same
/// channel. Returns None for a foreign/missing channel or reply target.
pub async fn insert_message(
    scope: &WorkspaceScope,
    channel_id: &str,
    data: NewMessage<'_>,
) -> laravel::Result<Option<Message>> {
    if scope
        .find::<Channel>(channel_id.to_owned())
        .await?
        .is_none()
    {
        return Ok(None);
    }
    if let Some(reply) = data.reply_to_id
        && message(scope, channel_id, reply).await?.is_none()
    {
        return Ok(None);
    }

    WorkspaceScope::create(
        scope,
        Uuid::new_v4().to_string(),
        (),
        ScopedChanges::default()
            .set(Message::channel_id, channel_id)?
            .set(Message::author_id, data.author_id)?
            .set(Message::content, data.content)?
            .set(Message::reply_to_id, data.reply_to_id.map(str::to_owned))?
            .set(Message::timestamp, data.now)?
            .set(Message::created_at, data.now)?
            .set(Message::updated_at, data.now)?
            .set(Message::agent_run_id, data.run_id)?
            .set(Message::is_approval_request, data.approval_id.is_some())?
            .set(
                Message::approval_request_id,
                data.approval_id.map(str::to_owned),
            )?,
    )
    .await
}

/// Record an authorized edit. The service holds the channel lock and checks
/// that the message is live before using this write.
pub async fn edit_message(
    scope: &WorkspaceScope,
    id: &str,
    content: &str,
    now: Timestamp,
) -> laravel::Result<u64> {
    WorkspaceScope::update(
        scope,
        id.to_owned(),
        ScopedChanges::default()
            .set(Message::content, content)?
            .set(Message::edited_at, now)?
            .set(Message::updated_at, now)?,
    )
    .await
}

/// Move a message to trash while retaining its links for restoration.
pub async fn trash_message(
    scope: &WorkspaceScope,
    id: &str,
    actor: &str,
    now: Timestamp,
) -> laravel::Result<u64> {
    WorkspaceScope::update(
        scope,
        id.to_owned(),
        ScopedChanges::default()
            .set(Message::deleted_at, now)?
            .set(Message::deleted_by, actor)?,
    )
    .await
}

/// Change the pin and its provenance together.
pub async fn set_pin(
    scope: &WorkspaceScope,
    id: &str,
    pin: Option<(&str, Timestamp)>,
) -> laravel::Result<u64> {
    WorkspaceScope::update(
        scope,
        id.to_owned(),
        ScopedChanges::default()
            .set(Message::is_pinned, pin.is_some())?
            .set(
                Message::pinned_by_id,
                pin.map(|(actor, _)| actor.to_owned()),
            )?
            .set(Message::pinned_at, pin.map(|(_, now)| now))?,
    )
    .await
}

/// Read messages in descending timestamp/key order after channel authorization.
pub async fn history(
    scope: &WorkspaceScope,
    channel: &str,
    filters: MessagePage<'_>,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<Message>> {
    let mut query = live_messages(scope).filter(Message::channel_id.eq(channel));
    if let Some(reply) = filters.reply_to {
        query = query.filter(Message::reply_to_id.eq(reply));
    }
    if let Some(pinned) = filters.pinned {
        query = query.filter(Message::is_pinned.eq(pinned));
    }
    if let Some(before) = filters.before {
        query = query.filter(
            Message::created_at.lt(before.created_at)
                | (Message::created_at.eq(before.created_at) & Message::id.lt(before.id.as_str())),
        );
    }
    if let Some(after) = filters.after {
        query = query.filter(
            Message::created_at.gt(after.created_at)
                | (Message::created_at.eq(after.created_at) & Message::id.gt(after.id.as_str())),
        );
    }
    page(query, limit, cursor).await
}

/// Search the readable channel set using literal, bound ILIKE against the
/// existing trigram index on messages.content.
pub async fn search(
    scope: &WorkspaceScope,
    readable_channel_ids: &[String],
    text: &str,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<Message>> {
    let query = live_messages(scope)
        .filter(Message::channel_id.is_in(readable_channel_ids.to_vec()))
        .filter(Message::content.contains(text));
    page(query, limit, cursor).await
}

/// Count visible messages from other people after a member's mark or join time.
/// Deriving this from history keeps edits, trash and retries from drifting a
/// denormalized per-member counter.
pub async fn unread_count(scope: &WorkspaceScope, member: &ChannelMember) -> laravel::Result<u64> {
    let mut query = live_messages(scope)
        .filter(Message::channel_id.eq(member.channel_id.as_str()))
        .filter(Message::author_id.ne(member.user_id.as_str()));
    if let Some(boundary) = member.last_read_at.or(member.joined_at) {
        query = query.filter(Message::created_at.gt(boundary));
    }
    query.count().await
}

fn live_messages(scope: &WorkspaceScope) -> ScopedQuery<Message> {
    scope
        .query::<Message>()
        .filter(Message::deleted_at.is_null())
}

async fn page(
    query: ScopedQuery<Message>,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<Message>> {
    query
        .order_by(Message::created_at.desc())
        .order_by(Message::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
}

/// Return only the reactions on the already-authorized parent.
pub async fn reactions(scope: &WorkspaceScope, message_id: &str) -> laravel::Result<Vec<Reaction>> {
    scope
        .query::<Reaction>()
        .filter(Reaction::message_id.eq(message_id))
        .order_by(Reaction::id.asc())
        .get()
        .await
}

/// Resolve a reaction in its URL's parent message before authorizing removal.
pub async fn reaction(
    scope: &WorkspaceScope,
    message_id: &str,
    id: &str,
) -> laravel::Result<Option<Reaction>> {
    scope
        .query::<Reaction>()
        .filter(Reaction::message_id.eq(message_id) & Reaction::id.eq(id))
        .first()
        .await
}

/// Resolve the actor's current reaction to support idempotent retries.
pub async fn reaction_by_emoji(
    scope: &WorkspaceScope,
    message_id: &str,
    actor: &str,
    emoji: &str,
) -> laravel::Result<Option<Reaction>> {
    scope
        .query::<Reaction>()
        .filter(
            Reaction::message_id.eq(message_id)
                & Reaction::user_id.eq(actor)
                & Reaction::emoji.eq(emoji),
        )
        .first()
        .await
}

/// Insert under the live parent after applying post policy.
pub async fn insert_reaction(
    scope: &WorkspaceScope,
    message_id: &str,
    actor: &str,
    emoji: &str,
) -> laravel::Result<Option<Reaction>> {
    let now = Timestamp::now();
    WorkspaceScope::create(
        scope,
        Uuid::new_v4().to_string(),
        message_id.to_owned(),
        ScopedChanges::default()
            .set(Reaction::user_id, actor)?
            .set(Reaction::emoji, emoji)?
            .set(Reaction::created_at, now)?
            .set(Reaction::updated_at, now)?,
    )
    .await
}

/// Remove the reaction after the engine authorizes owner or moderation access.
pub async fn drop_reaction(scope: &WorkspaceScope, id: &str) -> laravel::Result<u64> {
    WorkspaceScope::delete::<Reaction>(scope, id.to_owned()).await
}

/// Fetch the Files references of a message after authorizing the channel.
pub async fn attachments(
    scope: &WorkspaceScope,
    message_id: &str,
) -> laravel::Result<Vec<Attachment>> {
    scope
        .query::<Attachment>()
        .filter(Attachment::message_id.eq(message_id))
        .order_by(Attachment::id.asc())
        .get()
        .await
}

/// Scope an attachment to the exact channel from its URL.
pub async fn attachment(
    scope: &WorkspaceScope,
    channel: &str,
    id: &str,
) -> laravel::Result<Option<Attachment>> {
    scope
        .query::<Attachment>()
        .filter(Attachment::channel_id.eq(channel) & Attachment::id.eq(id))
        .first()
        .await
}

/// Stage a chat reference only when both the file and channel are in scope.
/// The domain checks post policy and owns the uploader's Files record.
pub async fn stage_attachment(
    scope: &WorkspaceScope,
    channel_id: &str,
    file_id: &str,
) -> laravel::Result<Option<Attachment>> {
    if scope
        .find::<Channel>(channel_id.to_owned())
        .await?
        .is_none()
        || files::file(scope, file_id).await?.is_none()
    {
        return Ok(None);
    }
    WorkspaceScope::create(
        scope,
        Uuid::new_v4().to_string(),
        (),
        ScopedChanges::default()
            .set(Attachment::channel_id, channel_id)?
            .set(Attachment::file_id, file_id)?,
    )
    .await
}

/// Attach an uploader-owned staged file to a live message. The channel lock
/// serializes competing claims. A false result rolls back the whole post.
pub async fn claim_attachment(
    scope: &WorkspaceScope,
    message: &Message,
    id: &str,
) -> laravel::Result<bool> {
    let Some(reference) = attachment(scope, &message.channel_id, id).await? else {
        return Ok(false);
    };
    if reference.message_id.is_some() {
        return Ok(false);
    }
    let Some(file) = files::file(scope, &reference.file_id).await? else {
        return Ok(false);
    };
    if file.owner_id != message.author_id {
        return Ok(false);
    }
    Ok(WorkspaceScope::update(
        scope,
        id.to_owned(),
        ScopedChanges::default().set(Attachment::message_id, message.id.as_str())?,
    )
    .await?
        == 1)
}

/// Find the newest live transcript message before an exclusive day boundary.
pub(crate) async fn latest_transcript_timestamp(
    scope: &WorkspaceScope,
    channel: &str,
    before: Option<Timestamp>,
) -> laravel::Result<Option<Timestamp>> {
    let mut query = live_messages(scope).filter(Message::channel_id.eq(channel));
    if let Some(before) = before {
        query = query.filter(Message::timestamp.lt(before));
    }
    Ok(query
        .order_by(Message::timestamp.desc())
        .first()
        .await?
        .map(|row| row.timestamp))
}

/// Load one day in chronological keyset order, excluding deleted messages.
pub(crate) async fn transcript_messages(
    scope: &WorkspaceScope,
    channel: &str,
    start: Timestamp,
    end: Timestamp,
    after: Option<(Timestamp, &str)>,
    limit: usize,
) -> laravel::Result<Vec<Message>> {
    let mut query = live_messages(scope).filter(
        Message::channel_id.eq(channel) & Message::timestamp.ge(start) & Message::timestamp.lt(end),
    );
    if let Some((timestamp, id)) = after {
        query = query.filter(
            Message::timestamp.gt(timestamp)
                | (Message::timestamp.eq(timestamp) & Message::id.gt(id)),
        );
    }
    query
        .order_by(Message::timestamp.asc())
        .order_by(Message::id.asc())
        .limit(limit as u64)
        .get()
        .await
}
