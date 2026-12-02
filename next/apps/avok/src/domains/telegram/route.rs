//! Map authenticated Telegram senders and topics to governed Messenger posts.
//! Unknown senders remain untrusted inbox records with no workspace authority.

use laravel::{http::StatusCode, str::Uuid};
use opencompany_channels::{ConversationKind, Event, EventKind, Message};

use crate::{
    domains::{
        chat::{self, ChatAccess, MessageActor, MessageDraft},
        events::EventLog,
        runtime::plan_verified_message_replies,
    },
    http::auth::AuthorizedWorkspace,
    models::{
        chat::ChannelKind, global_tables, telegram, workspace_scope::WorkspaceScope, workspaces,
    },
};

use super::{deliver, link, settings::Connection};

/// Routing outcome stored for all aliases in a processed batch.
pub(super) struct Outcome {
    pub state: &'static str,
    pub runs: Vec<Uuid>,
}

impl Outcome {
    fn state(state: &'static str) -> Self {
        Self {
            state,
            runs: Vec::new(),
        }
    }
}

/// Convert verified events from one actor and lane to one governed message.
/// Every alias and scheduled run commits with the post and its event.
pub(super) async fn route(
    scope: &WorkspaceScope,
    events: &EventLog,
    connection: &Connection,
    batch: &[Event],
) -> laravel::Result<Outcome> {
    let Some(event) = batch.first() else {
        return Ok(Outcome::state("ignored"));
    };
    // Business and guest events have different reply envelopes. Retain the
    // verified receipt without treating their IDs as standard Bot API lanes.
    if !matches!(
        event.provider_kind.as_str(),
        "message" | "edited_message" | "callback_query"
    ) {
        return Ok(Outcome::state("ignored"));
    }
    let (Some(actor), Some(to)) = (&event.actor, &event.destination) else {
        return Ok(Outcome::state("ignored"));
    };
    if actor.is_bot || actor.is_chat || !connection.config.permits(&actor.id) {
        return Ok(Outcome::state("untrusted"));
    }
    if let EventKind::Button {
        interaction_id,
        action,
        ..
    } = &event.kind
    {
        if let Some(token) = action.as_deref().and_then(|data| data.strip_prefix("oa:")) {
            super::approvals::answer(scope, connection, actor, to, interaction_id, token).await?;
        }
        return Ok(Outcome::state("processed"));
    }
    let private = to.kind == ConversationKind::Direct && to.channel == actor.id;
    if let EventKind::Command {
        name, addressed_to, ..
    } = &event.kind
    {
        if addressed_to.as_ref().is_some_and(|to| {
            connection
                .config
                .bot_username
                .as_ref()
                .is_none_or(|name| !name.eq_ignore_ascii_case(to))
        }) {
            return Ok(Outcome::state("ignored"));
        }
        if name == "link" && private {
            let url = link::issue(scope, &connection.id, actor).await?;
            deliver::record_notice(
                scope,
                &connection.id,
                &format!("link:{}", event.idempotency_key),
                to,
                format!("Link your OpenCompany account: {url}"),
            )
            .await?;
            return Ok(Outcome::state("processed"));
        }
    }

    let Some(human) = global_tables::telegram_identity(&actor.id).await? else {
        return Ok(Outcome::state("untrusted"));
    };
    let workspace = match AuthorizedWorkspace::read_for_human(&human, scope.id()).await {
        Ok(workspace) => workspace,
        Err(error)
            if matches!(
                error.status(),
                StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
            ) =>
        {
            return Ok(Outcome::state("untrusted"));
        }
        Err(error) => return Err(error),
    };
    let access = ChatAccess::human(&workspace, &human);
    let mut lane = telegram::conversation_for_destination(scope, &connection.id, to).await?;
    if let EventKind::Command { name, .. } = &event.kind {
        let may_bind_group = to.kind == ConversationKind::Group
            && matches!(
                workspace.role(),
                Some(
                    opencompany_authz::policy::Role::Owner | opencompany_authz::policy::Role::Admin
                )
            );
        if name == "lane" && lane.is_none() && may_bind_group {
            if let Some(agent) = default_agent(scope, connection).await? {
                let channel = chat::create_channel(
                    &access,
                    "Telegram group",
                    ChannelKind::Private,
                    None,
                    std::slice::from_ref(&agent),
                )
                .await?;
                telegram::remember_conversation(scope, &connection.id, to, &channel.id, &agent)
                    .await?;
            }
            return Ok(Outcome::state("processed"));
        }
        return Ok(Outcome::state("ignored"));
    }
    if let EventKind::Edit { message } = &event.kind {
        let Some(lane) = lane.filter(|lane| lane.active() && lane.destination() == *to) else {
            return Ok(Outcome::state("ignored"));
        };
        let Some(mapping) = telegram::mapping_for_external(scope, &lane, &message.id)
            .await?
            .filter(|mapping| {
                mapping.mapping_type == "avok_inbound"
                    && mapping.avok_sender_id.as_deref() == Some(&actor.id)
                    && lane.channel_id.as_deref() == Some(mapping.channel_id.as_str())
            })
        else {
            return Ok(Outcome::state("ignored"));
        };
        // One part of a batched prompt cannot replace the other fragments.
        if telegram::has_split_alias(scope, &mapping).await? {
            return Ok(Outcome::state("ignored"));
        }
        chat::edit_message(
            events,
            &access,
            &mapping.channel_id,
            &mapping.message_id,
            &message.text,
        )
        .await?;
        return Ok(Outcome::state("processed"));
    }
    let messages: Vec<&Message> = batch
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::Message { message } | EventKind::File { message } => Some(message),
            _ => None,
        })
        .collect();
    let Some(first) = messages.first() else {
        return Ok(Outcome::state("ignored"));
    };
    if private
        && lane
            .as_ref()
            .is_none_or(|lane| lane.active() && lane.channel_id.is_none())
    {
        let Some(agent) = default_agent(scope, connection).await? else {
            return Ok(Outcome::state("ignored"));
        };
        // Topic channels are isolated from the web DM and each other.
        let channel = chat::create_channel(
            &access,
            "Telegram",
            ChannelKind::Private,
            None,
            std::slice::from_ref(&agent),
        )
        .await?;
        lane = Some(match lane {
            Some(lane) => telegram::bind_conversation(scope, lane.id, &channel.id, &agent).await?,
            None => {
                telegram::remember_conversation(scope, &connection.id, to, &channel.id, &agent)
                    .await?
            }
        });
    }
    let Some(lane) = lane.filter(|lane| lane.active() && lane.destination() == *to) else {
        return Ok(Outcome::state("ignored"));
    };
    let Some(channel) = lane.channel_id.as_deref() else {
        return Ok(Outcome::state("ignored"));
    };
    access.require_channel_post(channel).await?;
    let addressed = private
        || lane.mode == "free_response"
        || connection.config.free_response
        || connection
            .config
            .bot_username
            .as_deref()
            .is_some_and(|name| named(&first.text, name))
        || match first.reply_to.as_deref() {
            Some(id) => telegram::has_reply_delivery(scope, &lane, id).await?,
            None => false,
        };
    if !addressed && !lane.observed_context_enabled {
        return Ok(Outcome::state("ignored"));
    }

    let mut new = Vec::new();
    for message in messages {
        if telegram::mapping_for_external(scope, &lane, &message.id)
            .await?
            .is_none()
        {
            new.push(message);
        }
    }
    let Some(first) = new.first() else {
        return Ok(Outcome::state("processed"));
    };
    let parent = match first.reply_to.as_deref() {
        Some(id) => telegram::mapping_for_external(scope, &lane, id)
            .await?
            .map(|mapping| mapping.message_id),
        None => None,
    };
    let content = new
        .iter()
        .map(|message| {
            if message.text.trim().is_empty() && !message.files.is_empty() {
                "[Telegram attachment]".to_owned()
            } else {
                message.text.replace('\0', "")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    if content.trim().is_empty() {
        return Ok(Outcome::state("ignored"));
    }
    let draft = MessageDraft::new(&content, parent.as_deref(), &[])?;
    let row = Box::pin(chat::post_message(
        events,
        MessageActor::VerifiedHuman {
            workspace: &workspace,
            actor_id: &human,
        },
        channel,
        draft,
    ))
    .await?;
    for (index, message) in new.into_iter().enumerate() {
        let kind = if index == 0 {
            "avok_inbound"
        } else {
            "avok_split"
        };
        let id = telegram::map_message(
            scope,
            &lane,
            &message.id,
            &row.id,
            kind,
            &actor.id,
            &message.files,
        )
        .await?;
        if !message.files.is_empty() {
            super::media::EnrichTelegramMedia {
                workspace: scope.id(),
                id,
            }
            .dispatch()
            .await?;
        }
    }
    let mut runs = Vec::new();
    if addressed {
        let configured = lane
            .default_agent_id
            .as_deref()
            .or(connection.config.default_agent_id.as_deref());
        runs = Box::pin(plan_verified_message_replies(
            &workspace, &human, &row, configured,
        ))
        .await?;
    }
    Ok(Outcome {
        state: "processed",
        runs,
    })
}

/// Select only a current agent inside this tenant.
async fn default_agent(
    scope: &WorkspaceScope,
    connection: &Connection,
) -> laravel::Result<Option<String>> {
    let people = workspaces::list_participants(scope).await?;
    let mut agents = people.into_iter().filter(|person| person.kind == "agent");
    Ok(match &connection.config.default_agent_id {
        Some(id) => agents.find(|agent| &agent.id == id),
        None => agents.next(),
    }
    .map(|agent| agent.id))
}

/// Telegram usernames have ASCII token boundaries.
fn named(text: &str, name: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '@' | '_'))
        .any(|token| {
            token
                .strip_prefix('@')
                .is_some_and(|token| token.eq_ignore_ascii_case(name))
        })
}
