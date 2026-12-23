//! Authenticate original bytes before decoding any Slack event or form.
//! Provider payloads may contain response URLs and must be kept in the app's
//! protected receipt store.

use hmac::{Hmac, KeyInit, Mac};
use http::{Method, Response, header::CONTENT_TYPE};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    Actor, ConversationKind, Destination, Error, Event, EventKind, FileRef, Inbound, Message,
    Webhook,
};

use super::{Config, to_markdown};

/// Verify a signed Slack POST, then prepare an acknowledgement without I/O.
pub(super) fn receive(config: &Config, request: Webhook<'_>) -> Result<Inbound, Error> {
    verify(&config.signing_secret, &request)?;
    let content_type = request
        .headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(str::trim);

    let (payload, form) = match content_type {
        Some(value) if value.eq_ignore_ascii_case("application/x-www-form-urlencoded") => {
            let mut fields = serde_json::Map::new();
            for (key, value) in form_urlencoded::parse(request.body) {
                if fields
                    .insert(key.into_owned(), Value::String(value.into_owned()))
                    .is_some()
                {
                    return Err(Error::Invalid("duplicate Slack form field"));
                }
            }
            if let Some(payload) = fields.get("payload").and_then(Value::as_str) {
                (decode(payload.as_bytes())?, true)
            } else if fields.get("ssl_check").and_then(Value::as_str) == Some("1") {
                return ack(Vec::new());
            } else if fields.contains_key("command") {
                (Value::Object(fields), true)
            } else {
                return Err(Error::Invalid("Slack form payload"));
            }
        }
        Some(value) if value.eq_ignore_ascii_case("application/json") => {
            (decode(request.body)?, false)
        }
        _ => return Err(Error::Invalid("Slack content type")),
    };

    let kind = field(&payload, "type");
    if !form && kind == Some("url_verification") {
        let challenge = field(&payload, "challenge").ok_or(Error::Invalid("Slack challenge"))?;
        let response = Response::builder()
            .header(CONTENT_TYPE, "application/json")
            .body(json!({"challenge": challenge}).to_string().into_bytes())
            .map_err(|_| Error::InvalidResponse)?;
        return Ok(Inbound {
            events: Vec::new(),
            response,
        });
    }

    // One Slack signing secret can cover several workspace installations.
    if let Some(team) = &config.team_id {
        let actual = field(&payload, "team_id")
            .or_else(|| field(&payload["team"], "id"))
            .or_else(|| field(&payload, "user_team"));
        if actual != Some(team.as_str()) {
            return Err(Error::Unauthorized);
        }
    }

    // Slack retries use the same event/trigger ID. A body hash covers signed
    // payloads with neither ID and never includes the HTTP retry headers.
    let key = || format!("slack:body:{}", hex::encode(Sha256::digest(request.body)));
    let events = if form {
        interaction(payload, key)?
    } else if kind == Some("event_callback") {
        normalize(config, payload)?.into_iter().collect()
    } else {
        vec![Event {
            idempotency_key: key(),
            actor: None,
            destination: None,
            provider_kind: kind.unwrap_or("unknown").into(),
            kind: EventKind::Provider,
            payload,
        }]
    };
    ack(events)
}

/// Check the replay window against trusted time and verify the MAC in constant time.
fn verify(secret: &str, request: &Webhook<'_>) -> Result<(), Error> {
    if request.method != Method::POST {
        return Err(Error::Invalid("Slack webhook method"));
    }
    let timestamp = request
        .headers
        .get("x-slack-request-timestamp")
        .and_then(|value| value.to_str().ok())
        .ok_or(Error::Unauthorized)?;
    let seconds: i64 = timestamp.parse().map_err(|_| Error::Unauthorized)?;
    if request.received_at.abs_diff(seconds) > 300 {
        return Err(Error::Unauthorized);
    }
    let signature = request
        .headers
        .get("x-slack-signature")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("v0="))
        .ok_or(Error::Unauthorized)?;
    let mut tag = [0; 32];
    hex::decode_to_slice(signature, &mut tag).map_err(|_| Error::Unauthorized)?;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|_| Error::Unauthorized)?;
    mac.update(b"v0:");
    mac.update(timestamp.as_bytes());
    mac.update(b":");
    mac.update(request.body);
    mac.verify_slice(&tag).map_err(|_| Error::Unauthorized)
}

/// Reject non-object payloads before dispatch.
fn decode(bytes: &[u8]) -> Result<Value, Error> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| Error::Invalid("Slack JSON payload"))?;
    if !value.is_object() {
        return Err(Error::Invalid("Slack JSON object"));
    }
    Ok(value)
}

/// Slack expects this response within three seconds. The app persists events first.
fn ack(events: Vec<Event>) -> Result<Inbound, Error> {
    Ok(Inbound {
        events,
        response: Response::new(Vec::new()),
    })
}

/// Read a nonempty string without coercing numeric IDs.
fn field<'a>(object: &'a Value, key: &str) -> Option<&'a str> {
    object.get(key)?.as_str().filter(|value| !value.is_empty())
}

/// Channel prefixes cover partial callback objects that omit channel_type.
fn destination(channel: &str, thread: Option<&str>, channel_type: Option<&str>) -> Destination {
    let kind = match channel_type {
        Some("im") | Some("D") => ConversationKind::Direct,
        Some("channel" | "group" | "mpim" | "C" | "G") => ConversationKind::Group,
        _ if channel.starts_with('D') => ConversationKind::Direct,
        _ if channel.starts_with(['C', 'G']) => ConversationKind::Group,
        _ => ConversationKind::Unknown,
    };
    Destination {
        channel: channel.into(),
        thread: thread.map(str::to_owned),
        kind,
    }
}

/// Retain provider actors even if the app has no workspace identity for them.
fn actor(id: Option<&str>, username: Option<&str>, is_bot: bool) -> Option<Actor> {
    Some(Actor {
        id: id?.into(),
        username: username.map(str::to_owned),
        is_bot,
        is_chat: false,
    })
}

/// Project Events API objects while retaining the authenticated envelope.
fn normalize(config: &Config, envelope: Value) -> Result<Option<Event>, Error> {
    let id = field(&envelope, "event_id").ok_or(Error::Invalid("Slack event ID"))?;
    let event = &envelope["event"];
    let event_type = field(event, "type").ok_or(Error::Invalid("Slack event type"))?;
    let subtype = field(event, "subtype");
    let message = if subtype == Some("message_changed") {
        &event["message"]
    } else {
        event
    };
    let previous = &event["previous_message"];
    let message_ts = field(message, "ts");
    let thread = field(message, "thread_ts")
        .or_else(|| field(previous, "thread_ts"))
        .filter(|root| Some(*root) != message_ts && Some(*root) != field(event, "deleted_ts"));
    let item = &event["item"];
    let channel = field(event, "channel")
        .or_else(|| field(event, "channel_id"))
        .or_else(|| field(item, "channel"));
    let channel_type = field(event, "channel_type").or_else(|| field(item, "channel_type"));
    let user = field(message, "user").or_else(|| field(message, "user_id"));
    let bot = field(message, "bot_id");
    let own_user = user.is_some() && user == config.bot_user_id.as_deref();
    let own_app = field(message, "app_id")
        .or_else(|| field(&message["bot_profile"], "app_id"))
        .is_some_and(|app| Some(app) == field(&envelope, "api_app_id"));
    let is_bot = bot.is_some() || field(message, "subtype") == Some("bot_message") || own_user;

    // Prevent the app's own sent messages coming back as new agent input.
    if matches!(event_type, "message" | "app_mention") && is_bot && (own_user || own_app) {
        return Ok(None);
    }

    let kind = match (event_type, subtype) {
        ("message", Some("message_changed")) => EventKind::Edit {
            message: normalize_message(message, thread)?,
        },
        ("message", Some("message_deleted")) => EventKind::Delete {
            message_ids: vec![
                field(event, "deleted_ts")
                    .ok_or(Error::Invalid("Slack deleted message ID"))?
                    .into(),
            ],
        },
        ("member_joined_channel" | "member_left_channel", _)
        | ("message", Some("channel_join" | "channel_leave" | "group_join" | "group_leave")) => {
            let member = user.ok_or(Error::Invalid("Slack member ID"))?;
            let left = event_type == "member_left_channel"
                || matches!(subtype, Some("channel_leave" | "group_leave"));
            EventKind::MemberChange {
                member_id: member.into(),
                old_status: None,
                new_status: if left { "left" } else { "member" }.into(),
                own_bot: own_user,
            }
        }
        (
            "message",
            None | Some("bot_message" | "file_share" | "thread_broadcast" | "reply_broadcast"),
        )
        | ("app_mention", _) => {
            let message = normalize_message(message, thread)?;
            if message.files.is_empty() {
                EventKind::Message { message }
            } else {
                EventKind::File { message }
            }
        }
        ("reaction_added" | "reaction_removed", _) if field(item, "type") == Some("message") => {
            let message_id =
                field(item, "ts").ok_or(Error::Invalid("Slack reaction message ID"))?;
            let reaction = field(event, "reaction").ok_or(Error::Invalid("Slack reaction name"))?;
            let (added, removed) = if event_type == "reaction_added" {
                (vec![reaction.into()], Vec::new())
            } else {
                (Vec::new(), vec![reaction.into()])
            };
            EventKind::Reaction {
                message_id: message_id.into(),
                added,
                removed,
                counts: Vec::new(),
            }
        }
        _ => EventKind::Provider,
    };
    let provider_kind = subtype
        .filter(|_| event_type == "message")
        .unwrap_or(event_type)
        .into();
    Ok(Some(Event {
        idempotency_key: format!("slack:event:{id}"),
        actor: actor(user.or(bot), field(message, "username"), is_bot),
        destination: channel.map(|channel| destination(channel, thread, channel_type)),
        provider_kind,
        kind,
        payload: envelope,
    }))
}

/// Keep Slack file IDs opaque and omit transient file URLs from shared references.
fn normalize_message(message: &Value, parent: Option<&str>) -> Result<Message, Error> {
    let id = field(message, "ts").ok_or(Error::Invalid("Slack message ID"))?;
    let files = message["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| {
            let file_id = field(file, "id")?;
            let mime = field(file, "mimetype");
            Some(FileRef {
                kind: match mime
                    .and_then(|mime| mime.split_once('/'))
                    .map(|(major, _)| major)
                {
                    Some("image") => "image",
                    Some("video") => "video",
                    Some("audio") => "audio",
                    _ => "document",
                }
                .into(),
                file_id: file_id.into(),
                file_unique_id: None,
                file_name: field(file, "name").map(str::to_owned),
                mime_type: mime.map(str::to_owned),
                size: file["size"].as_u64(),
            })
        })
        .collect();
    Ok(Message {
        id: id.into(),
        text: to_markdown(message["text"].as_str().unwrap_or_default()),
        reply_to: parent.map(str::to_owned),
        media_group: None,
        files,
    })
}

/// Block actions can contain several selections. Each receives its own stable
/// receipt key. Modal state and submission metadata remain on provider events.
fn interaction(payload: Value, fallback: impl FnOnce() -> String) -> Result<Vec<Event>, Error> {
    let kind = field(&payload, "type");
    // Trigger IDs authorize short-lived modal operations. Hash them before
    // including them in receipt keys, which can appear in queue diagnostics.
    let key = field(&payload, "trigger_id").map_or_else(fallback, |id| {
        format!("slack:trigger:{}", hex::encode(Sha256::digest(id)))
    });
    let user = &payload["user"];
    let actor = actor(
        field(user, "id").or_else(|| field(&payload, "user_id")),
        field(user, "username")
            .or_else(|| field(user, "name"))
            .or_else(|| field(&payload, "user_name")),
        false,
    );
    let channel = field(&payload["channel"], "id")
        .or_else(|| field(&payload["container"], "channel_id"))
        .or_else(|| field(&payload, "channel_id"));
    let thread = field(&payload["message"], "thread_ts");
    let route = channel.map(|channel| destination(channel, thread, None));
    if kind == Some("block_actions") {
        let actions = payload["actions"]
            .as_array()
            .ok_or(Error::Invalid("Slack block actions"))?;
        let message_id =
            field(&payload["message"], "ts").or_else(|| field(&payload["container"], "message_ts"));
        return Ok(actions
            .iter()
            .enumerate()
            .map(|(index, action)| {
                let id = format!("{key}:{index}");
                let kind = if field(action, "type") == Some("button") {
                    EventKind::Button {
                        interaction_id: id.clone(),
                        action: field(action, "value").map(str::to_owned),
                        message_id: message_id.map(str::to_owned),
                        inline_message_id: None,
                    }
                } else {
                    EventKind::Provider
                };
                Event {
                    idempotency_key: id,
                    actor: actor.clone(),
                    destination: route.clone(),
                    provider_kind: "block_actions".into(),
                    kind,
                    payload: payload.clone(),
                }
            })
            .collect());
    }

    let (provider_kind, kind) = if let Some(command) = field(&payload, "command") {
        let name = command
            .strip_prefix('/')
            .filter(|name| !name.is_empty())
            .ok_or(Error::Invalid("Slack command name"))?;
        let argument = payload["text"].as_str().unwrap_or_default();
        (
            "slash_command".into(),
            EventKind::Command {
                name: name.into(),
                addressed_to: None,
                argument: argument.into(),
                message: Message {
                    id: key.clone(),
                    text: format!("{command} {argument}").trim_end().into(),
                    reply_to: None,
                    media_group: None,
                    files: Vec::new(),
                },
            },
        )
    } else {
        (
            kind.ok_or(Error::Invalid("Slack interaction type"))?.into(),
            EventKind::Provider,
        )
    };
    Ok(vec![Event {
        idempotency_key: key,
        actor,
        destination: route,
        provider_kind,
        kind,
        payload,
    }])
}
