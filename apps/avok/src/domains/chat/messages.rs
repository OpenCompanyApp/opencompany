//! Governed message reads and writes with transactionally appended events.

use laravel::{http::StatusCode, str::Uuid, time::Timestamp};
use opencompany_authz::facts::{Channel as ChannelFacts, Context, OwnedChannelItem, ResourceKind};
use serde_json::json;

use crate::{
    domains::{
        account::{Notice, NoticeKind, publish},
        events::{Actor, ActorType, Causality, EventAudience, EventEnvelope, EventLog, EventRoute},
    },
    http::{
        api_v1::{ApiError, ErrorCode, ErrorEnvelope},
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{
        chat::{self, Message, MessagePage, NewMessage, Reaction},
        runtime,
        workspace_scope::WorkspaceScope,
        workspaces::{list_participants, participants},
    },
};

use super::{
    ChatAccess, MentionCandidate, MessageDraft, access::require_id, invalid,
    mentioned_participants, not_found,
};

/// Authenticated human or trusted runtime posting subject. Runtime callers pass
/// the scope and delegation from the stored run, never from tool arguments.
pub enum MessageActor<'a> {
    Human {
        workspace: &'a AuthorizedWorkspace,
        principal: &'a Principal,
    },
    /// A transport authenticated the external identity and resolved current
    /// human membership for that same actor and workspace.
    VerifiedHuman {
        workspace: &'a AuthorizedWorkspace,
        actor_id: &'a str,
    },
    Agent {
        workspace: &'a WorkspaceScope,
        agent_id: &'a str,
        on_behalf_of: Option<&'a str>,
        run_id: Option<Uuid>,
    },
}

/// Publish one message as a human or an agent, with any delegated human
/// intersected by the identity engine. All attachment claims and the durable
/// event commit with the message. A run can safely retry its final message.
pub async fn post_message(
    events: &EventLog,
    actor: MessageActor<'_>,
    channel_id: &str,
    draft: MessageDraft<'_>,
) -> laravel::Result<Message> {
    let (access, kind, run_id, on_behalf_of) = match actor {
        MessageActor::Human {
            workspace,
            principal,
        } => (
            ChatAccess::human(workspace, principal.id()),
            ActorType::Human,
            None,
            None,
        ),
        MessageActor::VerifiedHuman {
            workspace,
            actor_id,
        } => {
            if !workspace.facts().actors.contains_key(actor_id) {
                return Err(not_found());
            }
            (
                ChatAccess::human(workspace, actor_id),
                ActorType::Human,
                None,
                None,
            )
        }
        MessageActor::Agent {
            workspace,
            agent_id,
            on_behalf_of,
            run_id,
        } => (
            ChatAccess::for_agent(workspace, agent_id, on_behalf_of).await?,
            ActorType::Agent,
            run_id,
            on_behalf_of,
        ),
    };
    let scope = access.scope();

    chat::transaction(|| async {
        let (_, facts) = access.lock_readable(channel_id).await?;
        access.require_post(channel_id, facts.clone())?;

        let causality = if let Some(run_id) = run_id {
            // A run ID is a correlation key for this exact actor and channel.
            // The legacy database foreign key alone permits foreign-workspace runs.
            let run = runtime::find_run(scope, run_id)
                .await?
                .filter(|run| {
                    run.agent_id.as_deref() == Some(access.actor_id())
                        && run.channel_id.as_deref() == Some(channel_id)
                        && run.on_behalf_of_user_id.as_deref() == on_behalf_of
                })
                .ok_or_else(not_found)?;
            if let Some(message) =
                chat::message_for_run(scope, channel_id, access.actor_id(), run_id).await?
            {
                return Ok(message);
            }
            Some(Causality::from_event(
                run.causality_id.unwrap_or(run.id),
                u32::try_from(run.causality_depth)?,
                None,
            ))
        } else {
            None
        };
        let now = Timestamp::now();
        let message = chat::insert_message(
            scope,
            channel_id,
            NewMessage {
                author_id: access.actor_id(),
                content: draft.content(),
                reply_to_id: draft.reply_to_id(),
                run_id,
                approval_id: None,
                now,
            },
        )
        .await?
        .ok_or_else(not_found)?;

        // Hold the channel lock while validating every claim. A rejection or
        // EventLog failure rolls back the post, activity timestamp and claims.
        for id in draft.attachment_ids() {
            if !chat::claim_attachment(scope, &message, id).await? {
                return Err(not_found());
            }
        }
        chat::touch_channel(scope, channel_id, now).await?;

        let mentions = resolve_mentions(&access, channel_id, &facts, draft.content()).await?;
        append_change(
            events,
            &access,
            &message,
            kind,
            MessageChange::Posted {
                mentions,
                causality,
            },
        )
        .await?;
        Ok(message)
    })
    .await
}

/// A public-channel participant can be mentioned before joining, and an agent
/// can have an explicit grant. Resolve the names first, then use each matched
/// recipient's own workspace and channel facts to exclude hidden conversations.
async fn resolve_mentions(
    sender: &ChatAccess<'_>,
    channel_id: &str,
    channel: &ChannelFacts,
    content: &str,
) -> laravel::Result<Vec<String>> {
    if !content.contains('@') {
        return Ok(Vec::new());
    }
    let scope = sender.scope();
    let people = list_participants(scope).await?;
    let candidates: Vec<_> = people
        .iter()
        .map(|person| MentionCandidate {
            id: &person.id,
            name: &person.name,
        })
        .collect();
    let matches = mentioned_participants(content, sender.actor_id(), &candidates);
    let mut recipients = Vec::new();
    for person in people
        .iter()
        .filter(|person| matches.contains(&person.id.as_str()))
    {
        let readable = if person.kind == "agent" {
            ChatAccess::for_agent(scope, &person.id, None)
                .await
                .and_then(|access| access.require_read(channel_id, channel.clone()))
        } else {
            AuthorizedWorkspace::read_for_human(&person.id, scope.id())
                .await
                .and_then(|workspace| {
                    ChatAccess::human(&workspace, &person.id)
                        .require_read(channel_id, channel.clone())
                })
        };
        match readable {
            Ok(()) => recipients.push(person.id.clone()),
            Err(error)
                if matches!(
                    error.status(),
                    StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
                ) => {}
            Err(error) => return Err(error),
        }
    }
    recipients.sort_unstable();
    Ok(recipients)
}

/// Return a message from a readable channel. A visible channel never exposes
/// messages from other channels through their stable IDs.
pub async fn get_message(
    access: &ChatAccess<'_>,
    channel_id: &str,
    id: &str,
) -> laravel::Result<Message> {
    access.readable_channel(channel_id).await?;
    get_live(access.scope(), channel_id, id).await
}

/// History, reply, pin and anchor filters share the stable message order.
pub async fn history(
    access: &ChatAccess<'_>,
    channel_id: &str,
    reply_to: Option<&str>,
    pinned: Option<bool>,
    anchor: Option<(&str, bool)>,
    page: (u64, Option<&str>),
) -> laravel::Result<laravel::pagination::CursorPaginator<Message>> {
    access.readable_channel(channel_id).await?;
    let scope = access.scope();
    if let Some(root) = reply_to {
        require_id(root)?;
        if !chat::thread_exists(scope, channel_id, root).await? {
            return Err(not_found());
        }
    }
    let mut filters = MessagePage {
        reply_to,
        pinned,
        ..Default::default()
    };
    let anchor_message;
    if let Some((id, before)) = anchor {
        anchor_message = get_live(scope, channel_id, id).await?;
        if before {
            filters.before = Some(&anchor_message);
        } else {
            filters.after = Some(&anchor_message);
        }
    }
    chat::history(scope, channel_id, filters, page.0, page.1).await
}

/// Search only conversations the caller's identity can currently read.
pub async fn search_messages(
    access: &ChatAccess<'_>,
    text: &str,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<laravel::pagination::CursorPaginator<Message>> {
    if text.trim().is_empty() || text.contains('\0') || text.chars().count() > 255 {
        return Err(invalid(
            "q",
            "Enter a search term of at most 255 characters.",
        ));
    }
    let readable = access
        .readable_channels(None, None)
        .await?
        .into_iter()
        .map(|channel| channel.id)
        .collect::<Vec<_>>();
    chat::search(access.scope(), &readable, text, limit, cursor).await
}

/// Edit a live message as its author after rechecking posting authority.
pub async fn edit_message(
    events: &EventLog,
    access: &ChatAccess<'_>,
    channel_id: &str,
    id: &str,
    content: &str,
) -> laravel::Result<Message> {
    let scope = access.scope();
    chat::transaction(|| async {
        let (_, facts) = access.lock_readable(channel_id).await?;
        access.require_post(channel_id, facts)?;
        let message = get_live(scope, channel_id, id).await?;
        if message.author_id != access.actor_id() {
            return Err(ApiError {
                status: StatusCode::FORBIDDEN,
                body: ErrorEnvelope::new(
                    ErrorCode::AuthorizationReason("message_owner_required".into()),
                    "Only the author can edit this message.",
                ),
            }
            .into_laravel_error());
        }
        if content.contains('\0')
            || content.chars().count() > 100_000
            || (content.trim().is_empty() && chat::attachments(scope, id).await?.is_empty())
        {
            return Err(invalid(
                "content",
                "Provide text of at most 100,000 characters or retain an attachment.",
            ));
        }
        if message.content == content {
            return Ok(message);
        }
        chat::edit_message(scope, id, content, Timestamp::now()).await?;
        let message = get_live(scope, channel_id, id).await?;
        append_change(
            events,
            access,
            &message,
            ActorType::Human,
            MessageChange::Edited,
        )
        .await?;
        Ok(message)
    })
    .await
}

/// Trash a message using the engine's ownership and DM moderation rules.
pub async fn delete_message(
    events: &EventLog,
    access: &ChatAccess<'_>,
    channel_id: &str,
    id: &str,
) -> laravel::Result<()> {
    let scope = access.scope();
    chat::transaction(|| async {
        let (_, facts) = access.lock_readable(channel_id).await?;
        let message = get_live(scope, channel_id, id).await?;
        access.authorize(
            "message.delete",
            Some((id, ResourceKind::Message(owned(&message.author_id, facts)))),
            Context::None,
        )?;
        chat::trash_message(scope, id, access.actor_id(), Timestamp::now()).await?;
        append_change(
            events,
            access,
            &message,
            ActorType::Human,
            MessageChange::Deleted,
        )
        .await
    })
    .await
}

/// Apply an idempotent emoji reaction in a channel the caller can post to.
pub async fn add_reaction(
    events: &EventLog,
    access: &ChatAccess<'_>,
    channel_id: &str,
    id: &str,
    emoji: &str,
) -> laravel::Result<Reaction> {
    if emoji.contains('\0') || emoji.trim().is_empty() || emoji.chars().count() > 64 {
        return Err(invalid("emoji", "Enter an emoji of at most 64 characters."));
    }
    let scope = access.scope();
    chat::transaction(|| async {
        let (_, facts) = access.lock_readable(channel_id).await?;
        access.require_post(channel_id, facts)?;
        let message = get_live(scope, channel_id, id).await?;
        if let Some(reaction) = chat::reaction_by_emoji(scope, id, access.actor_id(), emoji).await?
        {
            return Ok(reaction);
        }
        let reaction = chat::insert_reaction(scope, id, access.actor_id(), emoji)
            .await?
            .ok_or_else(not_found)?;
        append_change(
            events,
            access,
            &message,
            ActorType::Human,
            MessageChange::ReactionAdded(&reaction.id),
        )
        .await?;
        Ok(reaction)
    })
    .await
}

/// Resolve both parents before evaluating reaction ownership and moderation.
pub async fn remove_reaction(
    events: &EventLog,
    access: &ChatAccess<'_>,
    channel_id: &str,
    id: &str,
    reaction_id: &str,
) -> laravel::Result<()> {
    require_id(reaction_id)?;
    let scope = access.scope();
    chat::transaction(|| async {
        let (_, facts) = access.lock_readable(channel_id).await?;
        let message = get_live(scope, channel_id, id).await?;
        let reaction = chat::reaction(scope, id, reaction_id)
            .await?
            .ok_or_else(not_found)?;
        access.authorize(
            "message.reaction.remove",
            Some((
                reaction_id,
                ResourceKind::Reaction(owned(&reaction.user_id, facts)),
            )),
            Context::None,
        )?;
        chat::drop_reaction(scope, reaction_id).await?;
        append_change(
            events,
            access,
            &message,
            ActorType::Human,
            MessageChange::ReactionRemoved(reaction_id),
        )
        .await
    })
    .await
}

/// Set the pin and append its change only when the pin state transitions.
pub async fn pin_message(
    events: &EventLog,
    access: &ChatAccess<'_>,
    channel_id: &str,
    id: &str,
    pinned: bool,
) -> laravel::Result<Message> {
    let scope = access.scope();
    chat::transaction(|| async {
        let (_, facts) = access.lock_readable(channel_id).await?;
        access.require_post(channel_id, facts)?;
        let message = get_live(scope, channel_id, id).await?;
        if message.is_pinned == pinned {
            return Ok(message);
        }
        chat::set_pin(
            scope,
            id,
            pinned.then(|| (access.actor_id(), Timestamp::now())),
        )
        .await?;
        let message = get_live(scope, channel_id, id).await?;
        append_change(
            events,
            access,
            &message,
            ActorType::Human,
            MessageChange::Pin(pinned),
        )
        .await?;
        Ok(message)
    })
    .await
}

async fn get_live(scope: &WorkspaceScope, channel_id: &str, id: &str) -> laravel::Result<Message> {
    require_id(id)?;
    chat::message(scope, channel_id, id)
        .await?
        .ok_or_else(not_found)
}

fn owned(owner: &str, channel: ChannelFacts) -> OwnedChannelItem {
    OwnedChannelItem {
        owner_id: Some(owner.into()),
        channel: Some(channel),
    }
}

enum MessageChange<'a> {
    Posted {
        mentions: Vec<String>,
        causality: Option<Causality>,
    },
    Edited,
    Deleted,
    ReactionAdded(&'a str),
    ReactionRemoved(&'a str),
    Pin(bool),
}

/// Route all message invalidations on their channel. Payloads contain change
/// metadata only. Clients reload the canonical resource under current policy.
async fn append_change(
    events: &EventLog,
    access: &ChatAccess<'_>,
    message: &Message,
    actor: ActorType,
    change: MessageChange<'_>,
) -> laravel::Result<()> {
    let (causality, recipients) = match &change {
        MessageChange::Posted {
            causality,
            mentions,
        } => (*causality, participants(access.scope(), mentions).await?),
        _ => (None, Vec::new()),
    };
    let (event_type, mut payload) = match change {
        MessageChange::Posted { mentions, .. } => {
            ("message.posted", json!({"mention_ids": mentions}))
        }
        MessageChange::Deleted => ("message.deleted", json!({})),
        MessageChange::Edited => ("message.updated", json!({"change": "edited"})),
        MessageChange::ReactionAdded(id) => (
            "message.updated",
            json!({"change": "reaction_added", "reaction_id": id}),
        ),
        MessageChange::ReactionRemoved(id) => (
            "message.updated",
            json!({"change": "reaction_removed", "reaction_id": id}),
        ),
        MessageChange::Pin(pinned) => (
            "message.updated",
            json!({"change": "pin", "pinned": pinned}),
        ),
    };
    let channel_id = stream_name::<opencompany_stream::Id>(&message.channel_id)?;
    payload["channel_id"] = json!(message.channel_id);
    payload["message_id"] = json!(message.id);

    let mut event = EventEnvelope::new(
        stream_name(event_type)?,
        stream_name("chat")?,
        Actor {
            kind: actor,
            id: Some(stream_name(access.actor_id())?),
        },
        EventAudience::Channel {
            channel_id: channel_id.clone(),
        },
    );
    event.route = Some(EventRoute::Message { channel_id });
    event.subject = Some(message.id.clone());
    if let Some(mentions) = payload
        .as_object_mut()
        .and_then(|object| object.remove("mention_ids"))
    {
        event.payload = Some(json!({"mention_ids": mentions}));
    }
    event.public_payload = Some(payload);
    event.run_id = message.agent_run_id;
    if let Some(causality) = causality {
        event.causality = causality;
    }
    let author = event.actor.clone();
    events.append_current(access.scope(), event).await?;
    // The existing mention resolver has checked each recipient's channel access.
    // Keep the durable inbox payload independent of private message content.
    for recipient in recipients.iter().filter(|person| person.kind == "human") {
        match publish(
            access.scope(),
            events,
            Notice {
                recipient: &recipient.id,
                actor: author.clone(),
                kind: NoticeKind::Mention,
                title: "Conversation mention",
                message: "You were mentioned in a conversation.",
                action_url: None,
            },
        )
        .await
        {
            Err(error) if error.status() == StatusCode::NOT_FOUND => {
                // A recipient may have left after mention resolution.
            }
            result => {
                result?;
            }
        }
    }
    Ok(())
}

fn stream_name<T: std::str::FromStr>(value: &str) -> laravel::Result<T> {
    value
        .parse()
        .map_err(|_| laravel::Error::msg("Invalid chat event identifier."))
}
