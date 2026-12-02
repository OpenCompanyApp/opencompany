//! Authenticated Bot Framework activities. The original signed service URL
//! remains in the payload for routing subsequent connector calls.

use serde_json::{Value, json};

use crate::{
    Actor, ConversationKind, Destination, Error, Event, EventKind, Inbound, Message, Webhook,
    connector_http::{json_response, receipt_hash, string},
    connector_jwt,
};

use super::{Teams, auth::ISSUER, outbound::service_url};

impl Teams {
    /// Verify the Connector JWT and its binding to the Teams channel and
    /// activity service URL before interpreting the activity's routing fields.
    pub(super) async fn inbound(&self, request: Webhook<'_>) -> Result<Inbound, Error> {
        let (claims, key) =
            connector_jwt::verify(&request, &self.keys, &[ISSUER], &self.app_id).await?;
        let payload: Value = serde_json::from_slice(request.body)
            .map_err(|_| Error::Invalid("Teams activity JSON"))?;
        let address = payload["serviceUrl"].as_str().ok_or(Error::Unauthorized)?;
        if payload["channelId"] != "msteams"
            || !key.endorsements.iter().any(|channel| channel == "msteams")
            || claims.service_url.as_deref() != Some(address)
            || service_url(address).ok().as_ref() != Some(&self.connector)
        {
            return Err(Error::Unauthorized);
        }
        parse(payload, self.bot_id.as_deref())
    }
}

/// Interpret recognized activities while preserving unfamiliar payloads.
fn parse(payload: Value, configured_bot: Option<&str>) -> Result<Inbound, Error> {
    let provider_kind = string(&payload, "/type").ok_or(Error::Invalid("Teams activity type"))?;
    let id = string(&payload, "/id");
    let reply_to = string(&payload, "/replyToId");
    let conversation =
        string(&payload, "/conversation/id").ok_or(Error::Invalid("Teams conversation"))?;
    let legacy_thread = conversation
        .split_once(";messageid=")
        .filter(|(_, root)| !root.is_empty());
    let channel = string(&payload, "/channelData/channel/id")
        .or_else(|| string(&payload, "/channelData/chat/id"))
        .unwrap_or_else(|| {
            legacy_thread
                .map_or(conversation.as_str(), |(channel, _)| channel)
                .to_owned()
        });
    let destination = Destination {
        channel,
        thread: string(&payload, "/channelData/replyChain/id")
            .or_else(|| legacy_thread.map(|(_, root)| root.to_owned())),
        kind: match payload["conversation"]["conversationType"].as_str() {
            Some("personal") => ConversationKind::Direct,
            Some("groupChat") => ConversationKind::Group,
            Some("channel") => ConversationKind::Broadcast,
            _ => ConversationKind::Unknown,
        },
    };
    let recipient = string(&payload, "/recipient/id");
    let bot = configured_bot.or(recipient.as_deref());
    let actor = string(&payload, "/from/id").map(|id| Actor {
        is_bot: Some(id.as_str()) == bot || payload["from"]["role"] == "bot",
        is_chat: false,
        username: string(&payload, "/from/name"),
        id,
    });
    let receipt_id = match id.as_ref() {
        Some(id) => json!(["id", id]),
        None => json!(["hash", receipt_hash(&payload)?]),
    };
    let key = json!([destination.channel, provider_kind, receipt_id]).to_string();
    let mut response = http::Response::new(Vec::new());
    let mut kinds = Vec::new();
    let action_id = callback(&payload, &provider_kind);
    match provider_kind.as_str() {
        "message" | "invoke" if action_id.is_some() => {
            kinds.push(EventKind::Button {
                interaction_id: id.unwrap_or_else(|| key.clone()),
                action: action_id,
                message_id: reply_to,
                inline_message_id: None,
            });
            if payload["name"] == "adaptiveCard/action" {
                response = json_response(&json!({
                    "statusCode": 200,
                    "type": "application/vnd.microsoft.activity.message",
                    "value": "Received",
                }))?;
            }
        }
        "message" => {
            let id = id.ok_or(Error::Invalid("Teams message id"))?;
            let mut text = string(&payload, "/text").unwrap_or_default();
            if let Some(entities) = payload["entities"].as_array() {
                for entity in entities {
                    if entity["type"] == "mention"
                        && bot.is_some()
                        && entity["mentioned"]["id"].as_str() == bot
                        && let Some(mention) = string(entity, "/text")
                    {
                        text = text.replace(&mention, "");
                    }
                }
            }
            kinds.push(EventKind::Message {
                message: Message {
                    id,
                    text: text.trim().to_owned(),
                    reply_to,
                    media_group: None,
                    files: Vec::new(),
                },
            });
        }
        "conversationUpdate" => {
            for (field, status) in [("membersAdded", "member"), ("membersRemoved", "left")] {
                if let Some(members) = payload[field].as_array() {
                    for member_id in members.iter().filter_map(|member| string(member, "/id")) {
                        kinds.push(EventKind::MemberChange {
                            own_bot: Some(member_id.as_str()) == bot,
                            member_id,
                            old_status: None,
                            new_status: status.into(),
                        });
                    }
                }
            }
        }
        "messageReaction" => {
            let message_id = reply_to.ok_or(Error::Invalid("Teams reaction target"))?;
            let reactions = |field: &str| {
                payload[field]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|reaction| string(reaction, "/type"))
                    .collect()
            };
            kinds.push(EventKind::Reaction {
                message_id,
                added: reactions("reactionsAdded"),
                removed: reactions("reactionsRemoved"),
                counts: Vec::new(),
            });
        }
        _ => {}
    }
    if kinds.is_empty() {
        kinds.push(EventKind::Provider);
        if payload["name"] == "adaptiveCard/action" {
            response = json_response(&json!({
                "statusCode": 400,
                "type": "application/vnd.microsoft.error",
                "value": {"code": "BadRequest", "message": "Unsupported card action"},
            }))?;
        }
    }
    let events = kinds
        .into_iter()
        .map(|kind| {
            let idempotency_key = match &kind {
                EventKind::MemberChange {
                    member_id,
                    new_status,
                    ..
                } => json!([key, member_id, new_status]).to_string(),
                _ => key.clone(),
            };
            Event {
                idempotency_key,
                actor: actor.clone(),
                destination: Some(destination.clone()),
                provider_kind: provider_kind.clone(),
                kind,
                payload: payload.clone(),
            }
        })
        .collect();
    Ok(Inbound { events, response })
}

/// A compatibility Submit can arrive as an invoke or a message with an object
/// value. Execute carries its data in the nested action.
fn callback(payload: &Value, kind: &str) -> Option<String> {
    if kind == "invoke" && payload["name"] == "adaptiveCard/action" {
        if !matches!(
            payload["value"]["action"]["type"].as_str(),
            Some("Action.Execute" | "Action.Submit")
        ) {
            return None;
        }
        return string(payload, "/value/action/data/actionId")
            .or_else(|| string(payload, "/value/action/verb"));
    }
    if kind == "message"
        || (kind == "invoke" && matches!(payload["name"].as_str(), None | Some("actionSubmit")))
    {
        return string(payload, "/value/actionId")
            .or_else(|| string(payload, "/value/action/data/actionId"));
    }
    None
}
