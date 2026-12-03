//! Topic-aware Telegram conversation and message aliases. Provider IDs are
//! meaningful only under the verified integration and its conversation.

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};
use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use opencompany_channels::{ConversationKind, Destination};

/// View of a configured Telegram lane. An archive or ignored mode cuts off
/// ingress and delivery even when a mapping still exists.
#[model(table = "telegram_conversations")]
pub(crate) struct Conversation {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub integration_setting_id: String,
    pub chat_id: String,
    pub chat_type: String,
    pub topic_id: Option<String>,
    pub direct_messages_topic_id: Option<String>,
    pub channel_id: Option<String>,
    pub default_agent_id: Option<String>,
    pub mode: String,
    pub observed_context_enabled: bool,
    pub archived_at: Option<Timestamp>,
}
impl ScopedModel for Conversation {
    type Owner = Direct;
}
impl WorkspaceOwned for Conversation {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

impl Conversation {
    /// Rebuild the exact adapter destination, including channel DM topics.
    pub fn destination(&self) -> Destination {
        Destination {
            channel: self.chat_id.clone(),
            thread: self
                .direct_messages_topic_id
                .as_ref()
                .map(|id| format!("direct:{id}"))
                .or_else(|| self.topic_id.clone()),
            kind: match self.chat_type.as_str() {
                "private" => ConversationKind::Direct,
                "group" | "supergroup" => ConversationKind::Group,
                "channel" => ConversationKind::Broadcast,
                _ => ConversationKind::Unknown,
            },
        }
    }

    /// The lane is available for routing and delivery.
    pub fn active(&self) -> bool {
        self.archived_at.is_none() && self.mode != "ignored"
    }
}

/// A Telegram message or split alias attached to a canonical Messenger message.
#[model(table = "telegram_message_mappings")]
pub(crate) struct Mapping {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub integration_setting_id: String,
    pub telegram_conversation_id: Uuid,
    pub channel_id: String,
    pub message_id: String,
    pub chat_id: String,
    pub topic_id: Option<String>,
    pub direct_messages_topic_id: Option<String>,
    pub telegram_message_id: String,
    pub mapping_type: String,
    pub avok_sender_id: Option<String>,
    pub avok_media: Option<serde_json::Value>,
    pub media_state: Option<String>,
    pub media_due_at: Option<Timestamp>,
    pub media_attempts: i32,
}
impl ScopedModel for Mapping {
    type Owner = Direct;
}
impl WorkspaceOwned for Mapping {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Look up a topic by its opaque provider address. Historical duplicate
/// nullable keys are accepted only when they identify a single lane.
pub(crate) async fn conversation_for_destination(
    scope: &WorkspaceScope,
    setting: &str,
    target: &Destination,
) -> laravel::Result<Option<Conversation>> {
    let (topic, dm) = topic_ids(target);
    let mut rows = scope
        .query::<Conversation>()
        .filter(
            Conversation::integration_setting_id.eq(setting)
                & Conversation::chat_id.eq(&target.channel),
        )
        .filter(Conversation::topic_id.eq(topic) & Conversation::direct_messages_topic_id.eq(dm))
        .limit(2)
        .get()
        .await?;
    if rows.len() > 1 {
        return Err(laravel::Error::msg(
            "Telegram destination has more than one lane.",
        ));
    }
    Ok(rows.pop())
}

/// Resolve an ID in the workspace.
pub(crate) async fn conversation(
    scope: &WorkspaceScope,
    id: Uuid,
) -> laravel::Result<Option<Conversation>> {
    scope.find(id).await
}

/// Bind a private destination to the governed channel created by Messenger.
/// The caller serializes the lane lookup and creation.
pub(crate) async fn remember_conversation(
    scope: &WorkspaceScope,
    setting: &str,
    target: &Destination,
    channel_id: &str,
    agent: &str,
) -> laravel::Result<Conversation> {
    let (topic, dm) = topic_ids(target);
    WorkspaceScope::create::<Conversation>(
        scope,
        Uuid::new_v4(),
        (),
        ScopedChanges::default()
            .set(Conversation::integration_setting_id, setting)?
            .set(Conversation::chat_id, &target.channel)?
            .set(
                Conversation::chat_type,
                if target.kind == ConversationKind::Direct {
                    "private"
                } else {
                    "supergroup"
                },
            )?
            .set(Conversation::topic_id, topic)?
            .set(Conversation::direct_messages_topic_id, dm)?
            .set(Conversation::channel_id, Some(channel_id.to_owned()))?
            .set(Conversation::default_agent_id, Some(agent.to_owned()))?
            .set(Conversation::mode, "command_center")?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Missing inserted Telegram conversation."))
}

fn topic_ids(target: &Destination) -> (Option<String>, Option<String>) {
    match target.thread.as_deref() {
        Some(id) if id.starts_with("direct:") => (None, Some(id[7..].to_owned())),
        _ => (target.thread.clone(), None),
    }
}

/// Resolve an external message only within the authenticated lane.
pub(crate) async fn mapping_for_external(
    scope: &WorkspaceScope,
    lane: &Conversation,
    id: &str,
) -> laravel::Result<Option<Mapping>> {
    scope
        .query::<Mapping>()
        .filter(
            Mapping::telegram_conversation_id.eq(lane.id)
                & Mapping::integration_setting_id.eq(&lane.integration_setting_id),
        )
        .filter(Mapping::telegram_message_id.eq(id))
        .first()
        .await
}

/// Find the Telegram origin of one exact internal trigger, never a channel-wide
/// default that could forward unrelated web messages.
pub(crate) async fn mapping_for_message(
    scope: &WorkspaceScope,
    channel: &str,
    message: &str,
) -> laravel::Result<Option<Mapping>> {
    scope
        .query::<Mapping>()
        .filter(Mapping::channel_id.eq(channel) & Mapping::message_id.eq(message))
        .filter(Mapping::mapping_type.eq("avok_inbound"))
        .order_by(Mapping::id.asc())
        .first()
        .await
}

/// Persist a provider alias in the same commit as the Messenger operation.
pub(crate) async fn map_message(
    scope: &WorkspaceScope,
    lane: &Conversation,
    telegram_id: &str,
    message_id: &str,
    kind: &str,
    sender: &str,
    files: &[opencompany_channels::FileRef],
) -> laravel::Result<Uuid> {
    let channel = lane
        .channel_id
        .as_ref()
        .ok_or_else(|| laravel::abort(404))?;
    let id = Uuid::new_v4();
    WorkspaceScope::create::<Mapping>(
        scope,
        id,
        (),
        ScopedChanges::default()
            .set(
                Mapping::integration_setting_id,
                &lane.integration_setting_id,
            )?
            .set(Mapping::telegram_conversation_id, lane.id)?
            .set(Mapping::channel_id, channel)?
            .set(Mapping::message_id, message_id)?
            .set(Mapping::chat_id, &lane.chat_id)?
            .set(Mapping::topic_id, lane.topic_id.clone())?
            .set(
                Mapping::direct_messages_topic_id,
                lane.direct_messages_topic_id.clone(),
            )?
            .set(Mapping::telegram_message_id, telegram_id)?
            .set(Mapping::mapping_type, kind)?
            .set(Mapping::avok_sender_id, Some(sender.to_owned()))?
            .set(
                Mapping::avok_media,
                if files.is_empty() {
                    None
                } else {
                    Some(serde_json::to_value(files)?)
                },
            )?
            .set(
                Mapping::media_state,
                (!files.is_empty()).then_some("pending".to_owned()),
            )?
            .set(
                Mapping::media_due_at,
                (!files.is_empty()).then(Timestamp::now),
            )?,
    )
    .await?;
    Ok(id)
}

/// Replace a detached private lane's placement after Messenger creates an
/// authorized channel. The existing provider namespace and aliases survive.
pub(crate) async fn bind_conversation(
    scope: &WorkspaceScope,
    lane: Uuid,
    channel: &str,
    agent: &str,
) -> laravel::Result<Conversation> {
    WorkspaceScope::update::<Conversation>(
        scope,
        lane,
        ScopedChanges::default()
            .set(Conversation::channel_id, Some(channel.to_owned()))?
            .set(Conversation::default_agent_id, Some(agent.to_owned()))?,
    )
    .await?;
    conversation(scope, lane)
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Detach mappings whose channels disappeared or belong to another workspace.
/// A private conversation can subsequently rebind from its verified actor.
pub(crate) async fn detach_invalid(scope: &WorkspaceScope, setting: &str) -> laravel::Result<()> {
    for lane in scope
        .query::<Conversation>()
        .filter(
            Conversation::integration_setting_id.eq(setting)
                & Conversation::channel_id.is_not_null(),
        )
        .get()
        .await?
    {
        let Some(channel) = lane.channel_id else {
            continue;
        };
        if crate::models::chat::channel(scope, &channel)
            .await?
            .is_none()
        {
            WorkspaceScope::update::<Conversation>(
                scope,
                lane.id,
                ScopedChanges::default().set(Conversation::channel_id, None::<String>)?,
            )
            .await?;
        }
    }
    Ok(())
}

/// Detect merged messages whose individual provider fragments cannot be
/// edited without replacing someone else's text in the logical post.
pub(crate) async fn has_split_alias(
    scope: &WorkspaceScope,
    mapping: &Mapping,
) -> laravel::Result<bool> {
    scope
        .query::<Mapping>()
        .filter(
            Mapping::telegram_conversation_id.eq(mapping.telegram_conversation_id)
                & Mapping::message_id.eq(&mapping.message_id)
                & Mapping::mapping_type.eq("avok_split"),
        )
        .exists()
        .await
}
