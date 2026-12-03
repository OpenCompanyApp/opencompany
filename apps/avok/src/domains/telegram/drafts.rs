//! Best-effort private Telegram previews of visible assistant text. The model
//! stream never awaits the Bot API, and a draft is never a delivery receipt.

use std::time::Duration;

use laravel::str::Uuid;
use opencompany_channels::{
    Adapter, ConversationKind, Destination, Outbound, RichText, StreamPhase, Streaming,
};
use tokio::{
    sync::mpsc,
    time::{Instant, sleep_until},
};

use super::{
    deliver,
    settings::{ChatAdapterSettings, StoredSettings, TelegramSettings},
};
use crate::{
    http::auth::AuthorizedWorkspace,
    models::{global_tables, runtime::AgentRun, telegram, workspace_scope::WorkspaceScope},
};

/// Bound the memory used by provider deltas even when Telegram is slow.
pub(crate) struct DraftSink(mpsc::Sender<(u32, String)>);

impl DraftSink {
    /// Capture visible assistant text only. Backpressure drops previews and
    /// leaves the durable final reply to the normal queue.
    pub(crate) fn push(&self, turn: u32, text: &str) {
        let cap = text.floor_char_boundary(4096);
        let _ = self.0.try_send((turn, text[..cap].to_owned()));
    }
}

/// A verified private draft destination and its best-effort delta receiver.
pub(crate) struct DraftPreview {
    receiver: mpsc::Receiver<(u32, String)>,
    adapter: opencompany_channels::telegram::Telegram,
    to: Destination,
    id: String,
}

impl DraftPreview {
    /// Resolve drafts only for a currently valid private Telegram trigger.
    /// No configured Telegram origin means the runtime sends no preview.
    pub(crate) async fn open(
        scope: &WorkspaceScope,
        run: &AgentRun,
    ) -> laravel::Result<Option<(DraftSink, Self)>> {
        let settings = laravel::resolve::<TelegramSettings>().await?;
        if !settings.drafts {
            return Ok(None);
        }
        let (Some(channel), Some(trigger), Some(human)) = (
            run.channel_id.as_deref(),
            run.trigger_message_id.as_deref(),
            run.on_behalf_of_user_id.as_deref(),
        ) else {
            return Ok(None);
        };
        let Some(mapping) = telegram::mapping_for_message(scope, channel, trigger).await? else {
            return Ok(None);
        };
        let Some(external) = &mapping.avok_sender_id else {
            return Ok(None);
        };
        let Some(lane) = telegram::conversation(scope, mapping.telegram_conversation_id)
            .await?
            .filter(|lane| {
                lane.active()
                    && lane.channel_id.as_deref() == Some(channel)
                    && lane.integration_setting_id == mapping.integration_setting_id
            })
        else {
            return Ok(None);
        };
        let to = lane.destination();
        if to.kind != ConversationKind::Direct
            || &to.channel != external
            || global_tables::telegram_identity(external).await?.as_deref() != Some(human)
            || AuthorizedWorkspace::read_for_human(human, scope.id())
                .await
                .is_err()
        {
            return Ok(None);
        }
        let Some(connection) = StoredSettings
            .connection(scope, &lane.integration_setting_id)
            .await?
            .filter(|connection| connection.config.permits(external))
        else {
            return Ok(None);
        };
        let adapter = settings.adapter(&connection)?;
        if adapter.capabilities().streaming != Streaming::EphemeralDraft {
            return Ok(None);
        }
        let (sender, receiver) = mpsc::channel(16);
        // Telegram wants a nonzero signed integer, scoped to this chat.
        let bytes = Uuid::new_v4().into_bytes();
        let id = (i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) & i32::MAX)
            .max(1)
            .to_string();
        Ok(Some((
            DraftSink(sender),
            Self {
                receiver,
                adapter,
                to,
                id,
            },
        )))
    }

    /// Drive previews beside the runtime loop on the same task. Cancellation
    /// drops in-flight preview work as soon as a final answer is ready.
    pub(crate) async fn drive(preview: Option<Self>) {
        let Some(mut preview) = preview else {
            return;
        };
        let mut turn = None;
        let mut text = String::new();
        let mut next = Instant::now() + Duration::from_millis(750);
        while let Some((current, fragment)) = preview.receiver.recv().await {
            sleep_until(next).await;
            update(&mut turn, &mut text, current, &fragment);
            while let Ok((current, fragment)) = preview.receiver.try_recv() {
                update(&mut turn, &mut text, current, &fragment);
            }
            if text.trim().is_empty() {
                continue;
            }
            let rich = RichText::text(deliver::parts(&text).first().copied().unwrap_or_default());
            let response = preview
                .adapter
                .deliver(Outbound::Stream {
                    to: &preview.to,
                    id: &preview.id,
                    phase: StreamPhase::Draft,
                    text: &rich,
                })
                .await;
            let delay = match response {
                Err(error) => match deliver::retry_delay(&error) {
                    Some(delay) => Duration::from_secs(delay as u64),
                    None => break,
                },
                Ok(_) => Duration::from_millis(750),
            };
            next = Instant::now() + delay;
        }
    }
}

fn update(turn: &mut Option<u32>, text: &mut String, current: u32, fragment: &str) {
    if *turn != Some(current) {
        text.clear();
        *turn = Some(current);
    }
    let remaining = 8192_usize.saturating_sub(text.len());
    text.push_str(&fragment[..fragment.floor_char_boundary(remaining.min(fragment.len()))]);
}
