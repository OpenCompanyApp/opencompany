//! Telegram webhook verification and lossless dispatch across Bot API versions.
//! Parse the envelope independently of SDK update enums so new Telegram update
//! fields survive in the authenticated receipt even before the SDK models them.

mod media;
mod prompt;

use std::collections::BTreeSet;

use serde_json::Value;
use subtle::ConstantTimeEq;

use crate::{
    Actor, ConversationKind, Destination, Error, Event, EventKind, Inbound, Message, ReactionCount,
    ThreadAction, Webhook,
};

/// Header Telegram sets when a webhook is registered with a secret token.
pub const SECRET_HEADER: &str = "x-telegram-bot-api-secret-token";

/// The PHP receipt classifier's vocabulary, plus draft-generation stop events.
const KINDS: &[&str] = &[
    "message",
    "edited_message",
    "channel_post",
    "edited_channel_post",
    "inline_query",
    "chosen_inline_result",
    "callback_query",
    "shipping_query",
    "pre_checkout_query",
    "message_reaction",
    "message_reaction_count",
    "chat_member",
    "my_chat_member",
    "business_connection",
    "business_message",
    "edited_business_message",
    "deleted_business_messages",
    "guest_message",
    "purchased_paid_media",
    "poll",
    "poll_answer",
    "chat_join_request",
    "chat_boost",
    "removed_chat_boost",
    "managed_bot",
    "stopped_message_generation",
];

/// Verify the single secret header before parsing unchecked JSON.
pub(super) fn receive(request: Webhook<'_>, secret: &str) -> Result<Inbound, Error> {
    let mut headers = request.headers.get_all(SECRET_HEADER).iter();
    let token = headers.next().ok_or(Error::Unauthorized)?;
    if headers.next().is_some() || !bool::from(token.as_bytes().ct_eq(secret.as_bytes())) {
        return Err(Error::Unauthorized);
    }
    if request.method != http::Method::POST {
        return Err(Error::Invalid("expected POST"));
    }

    let event = parse(request.body)?;
    Ok(Inbound {
        events: vec![event],
        response: http::Response::new(Vec::new()),
    })
}

/// Enforce the one-update/one-receipt invariant before dispatching the event.
fn parse(bytes: &[u8]) -> Result<Event, Error> {
    let mut value: Value =
        serde_json::from_slice(bytes).map_err(|_| Error::Invalid("Telegram update JSON"))?;
    let fields = value
        .as_object_mut()
        .ok_or(Error::Invalid("Telegram update object"))?;
    let id = fields
        .remove("update_id")
        .and_then(|id| id.as_u64())
        .ok_or(Error::Invalid("Telegram update_id"))?;
    let mut kinds = KINDS
        .iter()
        .copied()
        .filter(|kind| fields.contains_key(*kind));
    let provider_kind = kinds.next().unwrap_or("unknown");
    if kinds.next().is_some() {
        return Err(Error::Invalid("multiple Telegram update kinds"));
    }
    let payload = if provider_kind == "unknown" {
        value
    } else {
        fields
            .remove(provider_kind)
            .filter(Value::is_object)
            .ok_or(Error::Invalid("Telegram update payload"))?
    };
    let source = if provider_kind == "callback_query" {
        &payload["message"]
    } else {
        &payload
    };
    let destination = destination(source);
    let chat_actor = payload
        .get("sender_chat")
        .or_else(|| payload.get("actor_chat"))
        .filter(|v| v.is_object());
    let actor = match chat_actor {
        Some(chat) => actor(chat, true),
        None => ["from", "user", "voter_chat"]
            .into_iter()
            .find_map(|key| actor(&payload[key], key == "voter_chat")),
    };
    let kind = match provider_kind {
        "message"
        | "channel_post"
        | "business_message"
        | "guest_message"
        | "edited_message"
        | "edited_channel_post"
        | "edited_business_message" => {
            if destination.is_none() {
                return Err(Error::Invalid("Telegram message chat"));
            }
            message_kind(provider_kind, &payload)?
        }
        "callback_query" => EventKind::Button {
            interaction_id: required_id(&payload["id"])?,
            action: string(&payload["data"]),
            message_id: id_string(&source["message_id"]),
            inline_message_id: string(&payload["inline_message_id"]),
        },
        "message_reaction" | "message_reaction_count" => reactions(&payload)?,
        "my_chat_member" | "chat_member" => EventKind::MemberChange {
            member_id: required_id(&payload["new_chat_member"]["user"]["id"])?,
            old_status: string(&payload["old_chat_member"]["status"]),
            new_status: string(&payload["new_chat_member"]["status"])
                .ok_or(Error::Invalid("Telegram member status"))?,
            own_bot: provider_kind == "my_chat_member",
        },
        "deleted_business_messages" => EventKind::Delete {
            message_ids: items(&payload["message_ids"])
                .iter()
                .map(required_id)
                .collect::<Result<_, _>>()?,
        },
        _ => EventKind::Provider,
    };
    Ok(Event {
        idempotency_key: id.to_string(),
        actor,
        destination,
        provider_kind: provider_kind.to_owned(),
        kind,
        payload,
    })
}

/// Observe the provider's metadata and preserve command targeting for app routing.
fn message_kind(provider_kind: &str, body: &Value) -> Result<EventKind, Error> {
    let message = Message {
        id: required_id(&body["message_id"])?,
        text: prompt::message_text(body),
        reply_to: id_string(&body["reply_to_message"]["message_id"]),
        media_group: string(&body["media_group_id"]),
        files: media::files(body),
    };
    if provider_kind.starts_with("edited_") {
        return Ok(EventKind::Edit { message });
    }
    for (field, action) in [
        ("forum_topic_created", ThreadAction::Created),
        ("forum_topic_edited", ThreadAction::Edited),
        ("forum_topic_closed", ThreadAction::Closed),
        ("forum_topic_reopened", ThreadAction::Reopened),
        ("general_forum_topic_hidden", ThreadAction::Hidden),
        ("general_forum_topic_unhidden", ThreadAction::Unhidden),
    ] {
        if let Some(topic) = body.get(field).filter(|v| v.is_object()) {
            return Ok(EventKind::ThreadChange {
                action,
                title: string(&topic["name"]),
            });
        }
    }
    let text = body["text"].as_str().unwrap_or_default();
    let command_entity = items(&body["entities"])
        .iter()
        .any(|entity| entity["type"] == "bot_command" && entity["offset"].as_i64() == Some(0));
    // Preserve PHP's leading-slash fallback, retaining the target for the app's bot-username check.
    if provider_kind != "guest_message"
        && !text.is_empty()
        && (command_entity || text.starts_with('/'))
    {
        let (command, argument) = text.trim().split_once(' ').unwrap_or((text.trim(), ""));
        let (name, addressed_to) = command
            .split_once('@')
            .map_or((command, None), |(name, target)| {
                (name, Some(target.to_owned()))
            });
        return Ok(EventKind::Command {
            name: name.into(),
            addressed_to,
            argument: argument.into(),
            message,
        });
    }
    if message.files.is_empty() {
        Ok(EventKind::Message { message })
    } else {
        Ok(EventKind::File { message })
    }
}

/// Keep reaction changes sorted and deterministic, and preserve aggregate counts.
fn reactions(body: &Value) -> Result<EventKind, Error> {
    fn reaction_id(reaction: &Value) -> Option<String> {
        match reaction["type"].as_str()? {
            "emoji" => string(&reaction["emoji"]),
            "custom_emoji" => Some(format!("custom:{}", reaction["custom_emoji_id"].as_str()?)),
            "paid" => Some("paid".into()),
            _ => None,
        }
    }
    let before: BTreeSet<_> = items(&body["old_reaction"])
        .iter()
        .filter_map(reaction_id)
        .collect();
    let after: BTreeSet<_> = items(&body["new_reaction"])
        .iter()
        .filter_map(reaction_id)
        .collect();
    let counts = items(&body["reactions"])
        .iter()
        .filter_map(|r| {
            Some(ReactionCount {
                reaction: reaction_id(&r["type"])?,
                count: r["total_count"].as_u64()?,
            })
        })
        .collect();
    Ok(EventKind::Reaction {
        message_id: required_id(&body["message_id"])?,
        added: after.difference(&before).cloned().collect(),
        removed: before.difference(&after).cloned().collect(),
        counts,
    })
}

fn destination(body: &Value) -> Option<Destination> {
    let chat = &body["chat"];
    let kind = match chat["type"].as_str() {
        Some("private") => ConversationKind::Direct,
        Some("group" | "supergroup") => ConversationKind::Group,
        Some("channel") => ConversationKind::Broadcast,
        _ => ConversationKind::Unknown,
    };
    let thread = id_string(&body["direct_messages_topic"]["topic_id"])
        .or_else(|| id_string(&body["direct_messages_topic_id"]))
        .map(|id| format!("direct:{id}"))
        .or_else(|| id_string(&body["message_thread_id"]));
    Some(Destination {
        channel: id_string(&chat["id"])?,
        thread,
        kind,
    })
}

fn actor(body: &Value, is_chat: bool) -> Option<Actor> {
    Some(Actor {
        id: id_string(&body["id"])?,
        username: string(&body["username"]),
        is_bot: body["is_bot"].as_bool().unwrap_or(false),
        is_chat,
    })
}

fn id_string(value: &Value) -> Option<String> {
    value
        .as_i64()
        .map(|n| n.to_string())
        .or_else(|| string(value).filter(|s| !s.is_empty()))
}

fn required_id(value: &Value) -> Result<String, Error> {
    id_string(value).ok_or(Error::Invalid("missing Telegram object id"))
}

fn string(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
