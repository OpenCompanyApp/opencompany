//! Transient typing publishes through the workspace stream gateway.

use laravel::{
    container::Inject,
    http::{Json, NoContent},
    routing::Params,
};
use opencompany_stream::{Ephemeral, Id, Topic};
use serde::Deserialize;

use crate::{
    domains::{
        chat::{ChatAccess, not_found},
        events::{EventAudience, Gateway},
    },
    http::auth::{AuthorizedWorkspace, Principal},
    models::workspaces::participant,
};

use super::ChannelPath;

#[derive(Deserialize, laravel::validation::Validate)]
pub(crate) struct TypingInput {
    is_typing: bool,
}

/// Publish a transient typing frame with the authenticated participant's
/// identity. The gateway owns expiry, subscriber visibility and presence.
pub(crate) async fn typing(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    gateway: Inject<Gateway>,
    Params(path): Params<ChannelPath>,
    Json(input): Json<TypingInput>,
) -> laravel::Result<NoContent> {
    let access = ChatAccess::human(&workspace, principal.id());
    // Typing identifies the caller to readers of this channel.
    access.readable_channel(&path.channel).await?;
    let person = participant(access.scope(), principal.id())
        .await?
        .ok_or_else(not_found)?;
    let parse_id = |value: &str| {
        value
            .parse::<Id>()
            .map_err(|_| laravel::Error::msg("Invalid realtime identifier."))
    };
    let channel_id = parse_id(&path.channel)?;
    let user_id = parse_id(principal.id())?;
    gateway
        .publish(
            access.scope(),
            Topic::ChatTyping {
                channel_id: channel_id.clone(),
            },
            user_id.clone(),
            EventAudience::Channel { channel_id },
            Ephemeral::Typing {
                user_id,
                user_name: person.name,
                is_typing: input.is_typing,
            },
        )
        .map_err(|_| laravel::Error::msg("Could not publish the typing update."))?;
    Ok(NoContent)
}
