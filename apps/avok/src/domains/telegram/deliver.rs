//! Queue delivery and provider retry policy. Messenger commits an outbox row
//! before sending, and the same logical part can only be claimed once.

use laravel::{
    queue::{Attempt, Queueable, job},
    str::Uuid,
    time::{Span, Timestamp},
};
use opencompany_channels::{
    Adapter, Card, Content, Delivered, Destination, Error, Outbound, RichText, SendOptions,
};
use serde::{Deserialize, Serialize};

use super::settings::{ChatAdapterSettings, StoredSettings, TelegramSettings};
use crate::{
    domains::chat::ChatAccess,
    http::auth::AuthorizedWorkspace,
    models::{chat, global_tables, runtime::AgentRun, telegram, workspace_scope::WorkspaceScope},
};

const BOT_LIMIT: usize = 4096;

/// Split on Unicode boundaries while preserving the original text. Each part
/// is an independent immutable send, so retries never repeat prior parts.
pub fn parts(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut units = 0;
    for (offset, ch) in text.char_indices() {
        if units + ch.len_utf16() > BOT_LIMIT {
            parts.push(&text[start..offset]);
            start = offset;
            units = 0;
        }
        units += ch.len_utf16();
    }
    if start < text.len() {
        parts.push(&text[start..]);
    }
    parts
}

/// Telegram explicitly rejected a rate-limited send, so retrying is safe.
/// A network timeout or invalid response leaves delivery outcome unknown.
pub fn retry_delay(error: &Error) -> Option<i64> {
    match error {
        Error::RateLimited { retry_after } => Some(retry_after.map_or(15, |delay| {
            i64::try_from(
                delay
                    .as_secs()
                    .saturating_add(u64::from(delay.subsec_nanos() != 0)),
            )
            .unwrap_or(i64::MAX)
            .max(1)
        })),
        _ => None,
    }
}

/// A verified external identity must still represent the human whose
/// delegated run produced this reply when the queue attempts delivery.
#[derive(Deserialize, Serialize)]
pub(super) struct ReplyBinding {
    pub lane: Uuid,
    pub channel: String,
    pub agent: Option<String>,
    pub human: String,
    pub external: String,
}

/// Durable, secret-free network inputs. Link payloads are confined to the
/// outbox and never projected through diagnostics.
#[derive(Deserialize, Serialize)]
struct Payload {
    to: Destination,
    operation: Operation,
    binding: Option<ReplyBinding>,
    #[serde(default)]
    local_message: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Operation {
    Text {
        text: String,
        reply_to: Option<String>,
    },
    Approval {
        id: String,
        card: Box<Card>,
        expires: Timestamp,
    },
    Callback {
        id: String,
        text: String,
    },
}

/// Queue all parts under the runtime completion transaction. Only a run
/// triggered by a mapped Telegram message can publish to its Telegram lane.
pub(crate) async fn record_reply(scope: &WorkspaceScope, run: &AgentRun) -> laravel::Result<()> {
    let (Some(trigger), Some(human), Some(channel), Some(agent)) = (
        run.trigger_message_id.as_deref(),
        run.on_behalf_of_user_id.as_deref(),
        run.channel_id.as_deref(),
        run.agent_id.as_deref(),
    ) else {
        return Ok(());
    };
    let Some(mapping) = telegram::mapping_for_message(scope, channel, trigger).await? else {
        return Ok(());
    };
    let Some(message) = chat::message_for_run(scope, channel, agent, run.id)
        .await?
        .filter(|message| message.deleted_at.is_none())
    else {
        return Ok(());
    };
    let Some(lane) = telegram::conversation(scope, mapping.telegram_conversation_id)
        .await?
        .filter(|lane| {
            lane.active()
                && lane.channel_id.as_deref() == Some(message.channel_id.as_str())
                && lane.integration_setting_id == mapping.integration_setting_id
        })
    else {
        return Ok(());
    };
    let Some(origin) = mapping.avok_sender_id else {
        return Ok(());
    };
    let mut previous = None;
    for (index, text) in parts(&message.content).into_iter().enumerate() {
        let binding = ReplyBinding {
            lane: lane.id,
            channel: channel.to_owned(),
            agent: Some(agent.to_owned()),
            human: human.to_owned(),
            external: origin.clone(),
        };
        let payload = Payload {
            to: lane.destination(),
            operation: Operation::Text {
                reply_to: (index == 0).then(|| mapping.telegram_message_id.clone()),
                text: text.to_owned(),
            },
            binding: Some(binding),
            local_message: Some(message.id.clone()),
        };
        let key = format!("reply:{}:{index}", message.id);
        let id = store(scope, &lane.integration_setting_id, &key, payload, previous).await?;
        previous = Some(id);
    }
    Ok(())
}

/// Queue a public-safe, direct protocol response such as a link or help text.
pub(super) async fn record_notice(
    scope: &WorkspaceScope,
    setting: &str,
    key: &str,
    to: &Destination,
    text: String,
) -> laravel::Result<()> {
    store(
        scope,
        setting,
        key,
        Payload {
            to: to.clone(),
            operation: Operation::Text {
                text,
                reply_to: None,
            },
            binding: None,
            local_message: None,
        },
        None,
    )
    .await?;
    Ok(())
}

/// Bind a private routine notification to its current linked recipient/lane.
pub(super) async fn record_digest(
    scope: &WorkspaceScope,
    setting: &str,
    key: &str,
    lane: &telegram::Conversation,
    channel: &str,
    human: &str,
    text: String,
) -> laravel::Result<Uuid> {
    store(
        scope,
        setting,
        key,
        Payload {
            to: lane.destination(),
            operation: Operation::Text {
                text,
                reply_to: None,
            },
            binding: Some(ReplyBinding {
                lane: lane.id,
                channel: channel.to_owned(),
                agent: None,
                human: human.to_owned(),
                external: lane.chat_id.clone(),
            }),
            local_message: None,
        },
        None,
    )
    .await
}

/// Persist a redacted approval card. In the queue, eligibility is checked
/// again before the keyboard can reach the recipient.
pub(super) async fn record_approval(
    scope: &WorkspaceScope,
    lane: &telegram::Conversation,
    id: &str,
    card: Card,
    binding: ReplyBinding,
    expires: Timestamp,
) -> laravel::Result<()> {
    let key = format!("approval:{id}:{}", lane.id);
    store(
        scope,
        &lane.integration_setting_id,
        &key,
        Payload {
            to: lane.destination(),
            operation: Operation::Approval {
                id: id.to_owned(),
                card: Box::new(card),
                expires,
            },
            binding: Some(binding),
            local_message: None,
        },
        None,
    )
    .await?;
    Ok(())
}

/// Queue a Telegram callback acknowledgement. The message is safe for any
/// verified Bot API query and contains no approval or workspace data.
pub(super) async fn record_callback(
    scope: &WorkspaceScope,
    setting: &str,
    to: &Destination,
    id: &str,
    text: &str,
) -> laravel::Result<()> {
    store(
        scope,
        setting,
        &format!("callback:{id}"),
        Payload {
            to: to.clone(),
            operation: Operation::Callback {
                id: id.to_owned(),
                text: text.to_owned(),
            },
            binding: None,
            local_message: None,
        },
        None,
    )
    .await?;
    Ok(())
}

/// Secret-free protocol method for operations UI.
pub(crate) fn method(payload: &serde_json::Value) -> Option<&str> {
    match payload["operation"]["type"].as_str() {
        Some("text" | "approval") => Some("sendMessage"),
        Some("callback") => Some("answerCallbackQuery"),
        _ => payload["method"].as_str(),
    }
}

async fn store(
    scope: &WorkspaceScope,
    setting: &str,
    key: &str,
    payload: Payload,
    previous: Option<Uuid>,
) -> laravel::Result<Uuid> {
    let target = &payload.to;
    let (topic, direct_topic) = match target.thread.as_deref() {
        Some(id) if id.starts_with("direct:") => (None, Some(&id[7..])),
        id => (id, None),
    };
    let id = telegram::enqueue(
        scope,
        telegram::DeliveryDraft {
            setting,
            key,
            chat_id: &target.channel,
            topic,
            direct_topic,
            previous,
            payload: serde_json::to_value(&payload)?,
        },
    )
    .await?;
    // Laravel holds the physical job until the containing transaction commits.
    // Reconciliation republishes the row if the queue push is interrupted.
    let _ = SendDelivery {
        workspace: scope.id(),
        id,
    }
    .dispatch()
    .await;
    Ok(id)
}

/// Attempt a committed outbox item. The queue holds only its scoped address.
#[derive(Queueable)]
pub(crate) struct SendDelivery {
    pub workspace: Uuid,
    pub id: Uuid,
}

enum Admission {
    Send(Box<telegram::Delivery>),
    Wait(i64),
    Done,
}

#[job(name = "opencompany.telegram.deliver", retry_for = 24.hours(), timeout = 45.seconds())]
impl SendDelivery {
    /// Fence the request, verify the live route, and settle according to the
    /// adapter's typed result. Secrets and provider body text stay off the queue.
    async fn handle(self, attempt: &Attempt) -> laravel::Result<()> {
        let scope = WorkspaceScope::new(self.workspace);
        let row = match scope
            .serialize(async || admit(&scope, self.id).await)
            .await?
        {
            Admission::Wait(delay) => {
                attempt.release(Span::new().seconds(delay));
                return Ok(());
            }
            Admission::Done => return Ok(()),
            Admission::Send(row) => row,
        };
        let config = laravel::resolve::<TelegramSettings>().await?;
        let result = send(&scope, &config, &row).await;
        let (state, due, message) = match result {
            Ok(Some(Delivered::Message(message))) => ("sent", None, Some(message.id)),
            Ok(Some(_)) => ("sent", None, None),
            Ok(None) => ("cancelled", None, None),
            Err(SendError::Provider(error)) => match retry_delay(&error) {
                Some(delay) if row.attempts < 9 => {
                    let when = Timestamp::now().checked_add(Span::new().seconds(delay))?;
                    ("pending", Some(when), None)
                }
                _ if matches!(
                    error,
                    Error::Transport | Error::InvalidResponse | Error::Rejected { code: 500..=599 }
                ) =>
                {
                    ("uncertain", None, None)
                }
                _ => ("failed", None, None),
            },
            Err(SendError::Local) => ("failed", None, None),
        };
        scope
            .serialize(async || {
                if let Some(message) = message.as_deref() {
                    map_reply(&scope, &row, message).await?;
                }
                telegram::delivery_state(&scope, row.id, state, due, message).await
            })
            .await?;
        if let Some(when) = due {
            attempt.release(
                Span::new().seconds((when.as_second() - Timestamp::now().as_second()).max(1)),
            );
        }
        Ok(())
    }
}

/// Preserve the Telegram message ID as a thread anchor for future replies.
/// Only an exact runtime-produced message can be attached to a lane.
async fn map_reply(
    scope: &WorkspaceScope,
    delivery: &telegram::Delivery,
    external_id: &str,
) -> laravel::Result<()> {
    let Some(value) = delivery.request_payload.as_ref() else {
        return Ok(());
    };
    let payload: Payload = serde_json::from_value(value.clone())?;
    let (Some(binding), Some(message)) = (payload.binding, payload.local_message) else {
        return Ok(());
    };
    let Some(lane) = telegram::conversation(scope, binding.lane)
        .await?
        .filter(|lane| {
            lane.channel_id.as_deref() == Some(binding.channel.as_str())
                && lane.integration_setting_id == delivery.integration_setting_id
                && lane.destination() == payload.to
        })
    else {
        return Ok(());
    };
    if telegram::mapping_for_external(scope, &lane, external_id)
        .await?
        .is_none()
        && chat::message(scope, &binding.channel, &message)
            .await?
            .is_some()
    {
        telegram::map_message(
            scope,
            &lane,
            external_id,
            &message,
            "avok_outbound",
            &binding.external,
            &[],
        )
        .await?;
    }
    Ok(())
}

async fn admit(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<Admission> {
    let Some(row) = telegram::delivery(scope, id).await? else {
        return Ok(Admission::Done);
    };
    let Some(due) = row.available_at else {
        return Ok(Admission::Done);
    };
    let now = Timestamp::now();
    if due > now {
        return Ok(Admission::Wait((due.as_second() - now.as_second()).max(1)));
    }
    if row.status == "sending" {
        telegram::delivery_state(scope, row.id, "uncertain", None, None).await?;
        return Ok(Admission::Done);
    }
    if row.status != "pending" || row.avok_key.is_none() {
        return Ok(Admission::Done);
    }
    if let Some(previous_id) = row.previous_delivery_id {
        match telegram::delivery(scope, previous_id)
            .await?
            .as_ref()
            .map(|row| row.status.as_str())
        {
            Some("sent") => {}
            Some("pending" | "sending") => return Ok(Admission::Wait(5)),
            _ => {
                telegram::delivery_state(scope, row.id, "blocked", None, None).await?;
                return Ok(Admission::Done);
            }
        }
    }
    let expires = now + Span::new().minutes(2);
    telegram::claim_delivery(scope, &row, expires).await?;
    Ok(Admission::Send(Box::new(row)))
}

enum SendError {
    Provider(Error),
    Local,
}

async fn send(
    scope: &WorkspaceScope,
    settings: &TelegramSettings,
    row: &telegram::Delivery,
) -> Result<Option<Delivered>, SendError> {
    let Some(connection) = StoredSettings
        .connection(scope, &row.integration_setting_id)
        .await
        .map_err(|_| SendError::Local)?
    else {
        return Ok(None);
    };
    let mut payload: Payload =
        serde_json::from_value(row.request_payload.clone().ok_or(SendError::Local)?)
            .map_err(|_| SendError::Local)?;
    if let Some(binding) = &payload.binding {
        let lane = telegram::conversation(scope, binding.lane)
            .await
            .map_err(|_| SendError::Local)?;
        let identity = global_tables::telegram_identity(&binding.external)
            .await
            .map_err(|_| SendError::Local)?;
        if !lane.is_some_and(|lane| {
            lane.active()
                && lane.integration_setting_id == connection.id
                && lane.channel_id.as_deref() == Some(binding.channel.as_str())
                && lane.destination() == payload.to
        }) || identity.as_deref() != Some(&binding.human)
            || !connection.config.permits(&binding.external)
        {
            return Ok(None);
        }
        let permission = async {
            let workspace = AuthorizedWorkspace::read_for_human(&binding.human, scope.id()).await?;
            ChatAccess::human(&workspace, &binding.human)
                .readable_channel(&binding.channel)
                .await?;
            if let Some(agent) = &binding.agent {
                ChatAccess::for_agent(scope, agent, Some(&binding.human))
                    .await?
                    .require_channel_post(&binding.channel)
                    .await?;
            }
            if let Operation::Approval { id, card, expires } = &mut payload.operation {
                let row = crate::models::runtime::find_approval(scope, id)
                    .await?
                    .filter(|row| {
                        row.status == "pending"
                            && row.channel_id.as_deref() == Some(&binding.channel)
                    })
                    .ok_or_else(crate::domains::chat::not_found)?;
                if *expires <= Timestamp::now()
                    || !crate::domains::work::approvals::can_resolve(
                        &workspace,
                        &binding.human,
                        &row,
                    )
                    .await?
                {
                    card.buttons.clear();
                }
            }
            Ok::<_, laravel::Error>(())
        }
        .await;
        match permission {
            Ok(()) => {}
            Err(error) if matches!(error.status().as_u16(), 403 | 404) => return Ok(None),
            Err(_) => return Err(SendError::Local),
        }
    }
    let adapter = settings.adapter(&connection).map_err(SendError::Provider)?;
    let delivered = match payload.operation {
        Operation::Text { text, reply_to } => {
            adapter
                .deliver(Outbound::Send {
                    to: &payload.to,
                    content: &Content::Text(RichText::text(text)),
                    options: SendOptions {
                        reply_to: reply_to.as_deref(),
                        ..Default::default()
                    },
                })
                .await
        }
        Operation::Approval { card, .. } => {
            adapter
                .deliver(Outbound::Send {
                    to: &payload.to,
                    content: &Content::Card(*card),
                    options: SendOptions::default(),
                })
                .await
        }
        Operation::Callback { id, text } => {
            adapter
                .deliver(Outbound::Acknowledge {
                    interaction_id: &id,
                    text: Some(&text),
                })
                .await
        }
    };
    delivered.map(Some).map_err(SendError::Provider)
}
