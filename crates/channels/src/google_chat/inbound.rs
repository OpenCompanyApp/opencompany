//! Direct Google Chat interaction events. Workspace Events push and Workspace
//! add-ons have separate envelopes and trust contracts.

use serde_json::{Value, json};

use crate::{
    Actor, Content, ConversationKind, Destination, Error, Event, EventKind, Inbound, Message,
    Webhook,
    connector_http::{json_response, receipt_hash, string},
};

use super::{
    GoogleChat,
    outbound::thread,
    render::{check_size, message},
};

impl GoogleChat {
    /// Verify the interaction bearer token before inspecting the request body.
    pub(super) async fn inbound(&self, request: Webhook<'_>) -> Result<Inbound, Error> {
        self.audience.verify(&request, &self.keys).await?;
        let payload = serde_json::from_slice(request.body)
            .map_err(|_| Error::Invalid("Google Chat event JSON"))?;
        parse(payload, &self.bot_user_id)
    }
}

/// Map one authenticated Chat API event to an app-owned receipt.
fn parse(payload: Value, bot_user_id: &str) -> Result<Inbound, Error> {
    let provider_kind =
        string(&payload, "/type").ok_or(Error::Invalid("Google Chat interaction type"))?;
    let space = payload
        .get("space")
        .or_else(|| payload.pointer("/message/space"))
        .unwrap_or(&Value::Null);
    let thread_name =
        string(&payload, "/message/thread/name").or_else(|| string(&payload, "/thread/name"));
    let thread_key = string(&payload, "/message/thread/threadKey")
        .or_else(|| string(&payload, "/thread/threadKey"));
    let destination = string(space, "/name").map(|channel| Destination {
        channel,
        thread: thread_name.or_else(|| thread_key.map(|key| format!("key:{key}"))),
        kind: match space["spaceType"]
            .as_str()
            .or_else(|| space["type"].as_str())
        {
            _ if space["singleUserBotDm"] == true => ConversationKind::Direct,
            Some("DIRECT_MESSAGE" | "DM") => ConversationKind::Direct,
            Some("SPACE" | "ROOM" | "GROUP_CHAT") => ConversationKind::Group,
            _ => ConversationKind::Unknown,
        },
    });
    let actor_payload = if provider_kind == "MESSAGE" {
        payload
            .pointer("/message/sender")
            .or_else(|| payload.get("user"))
    } else {
        payload.get("user")
    };
    let actor = actor_payload.and_then(|user| {
        let id = string(user, "/name")?;
        Some(Actor {
            is_bot: id == bot_user_id || user["type"] == "BOT",
            is_chat: false,
            username: string(user, "/displayName"),
            id,
        })
    });
    let message_id = string(&payload, "/message/name");
    let idempotency_key = if let ("MESSAGE", Some(id)) = (provider_kind.as_str(), &message_id) {
        json!(["message", id]).to_string()
    } else {
        // Interaction callbacks have no universal delivery ID. Card clicks on
        // the same message remain distinct through eventTime and user/action data.
        format!("event:{}", receipt_hash(&payload)?)
    };
    let kind = match provider_kind.as_str() {
        "MESSAGE" => EventKind::Message {
            message: Message {
                id: message_id.ok_or(Error::Invalid("Google Chat message name"))?,
                text: payload["message"]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
                reply_to: string(&payload, "/message/quotedMessageMetadata/name"),
                media_group: None,
                files: Vec::new(),
            },
        },
        "ADDED_TO_SPACE" | "REMOVED_FROM_SPACE" => EventKind::MemberChange {
            member_id: bot_user_id.to_owned(),
            old_status: None,
            new_status: if provider_kind == "ADDED_TO_SPACE" {
                "member"
            } else {
                "left"
            }
            .into(),
            own_bot: true,
        },
        "CARD_CLICKED" => {
            let action = payload
                .pointer("/action/parameters")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|parameter| parameter["key"] == "actionId")
                .and_then(|parameter| string(parameter, "/value"))
                .or_else(|| string(&payload, "/common/parameters/actionId"))
                .or_else(|| string(&payload, "/action/actionMethodName"))
                .or_else(|| string(&payload, "/common/invokedFunction"));
            EventKind::Button {
                interaction_id: idempotency_key.clone(),
                action,
                message_id,
                inline_message_id: None,
            }
        }
        _ => EventKind::Provider,
    };
    if destination.is_none() && kind != EventKind::Provider {
        return Err(Error::Invalid("Google Chat event space"));
    }
    Ok(Inbound {
        events: vec![Event {
            idempotency_key,
            actor,
            destination,
            provider_kind,
            kind,
            payload,
        }],
        response: json_response(&json!({}))?,
    })
}

/// Render an app-authorized reply to a verified interaction. Return this
/// response in the webhook's response window after persisting the receipt.
/// For background replies, use the adapter's asynchronous send operation.
pub fn synchronous_reply(
    event: &Event,
    content: &Content,
) -> Result<http::Response<Vec<u8>>, Error> {
    let destination = event
        .destination
        .as_ref()
        .ok_or(Error::Invalid("Google Chat event space"))?;
    let mut body = message(content);
    match event.provider_kind.as_str() {
        "MESSAGE" | "ADDED_TO_SPACE" => {}
        "CARD_CLICKED" => body["actionResponse"] = json!({"type": "NEW_MESSAGE"}),
        _ => return Err(Error::Unsupported("Google Chat synchronous reply")),
    }
    if let Some((address, _)) = thread(destination)? {
        body["thread"] = address;
    }
    check_size(&body)?;
    json_response(&body)
}
