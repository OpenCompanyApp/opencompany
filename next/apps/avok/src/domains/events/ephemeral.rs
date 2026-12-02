//! Bounded volatile dispatch. Presence changes and their roster snapshot share
//! one boundary. No volatile payload enters the durable log or PostgreSQL NOTIFY.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use laravel::str::Uuid;
use opencompany_stream::{Ephemeral, Id, PresenceMember, Topic};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use super::EventAudience;
use crate::models::workspace_scope::WorkspaceScope;

const BUS_FRAMES: usize = 64;
const UPDATE_BYTES: usize = 32 * 1024;
const MAX_PRESENCE_MEMBERS: usize = 4096;
const MAX_ACTIVE_SOURCES: usize = 4096;
const MAX_PRESENCE_MEMBER_BYTES: usize = 1024;

/// Presence writes come from trusted app producers and target one visible user.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PresenceChange {
    Upsert {
        member: PresenceMember,
        audience: EventAudience,
    },
    Remove {
        user_id: Id,
    },
}

/// A producer request failed before reaching the volatile queue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EphemeralError {
    WrongTopic,
    TooLarge,
    PresenceCapacity,
    Unavailable,
}

/// Sender sequence identifies discontinuities that occur before the peer or
/// subscriber has a chance to queue the update. The lane assigns its own wire ID.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub(crate) struct OriginSequence {
    pub(crate) stream: Uuid,
    pub(crate) number: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) run: Option<Uuid>,
}

impl OriginSequence {
    fn new() -> Self {
        Self {
            stream: Uuid::new_v4(),
            number: 0,
            run: None,
        }
    }

    fn next(&mut self) -> Self {
        if self.number == u32::MAX {
            self.stream = Uuid::new_v4();
            self.number = 0;
        }
        self.number += 1;
        *self
    }
}

/// A candidate update. The lane applies authorization before assigning sequence.
pub(crate) struct Update {
    pub(crate) workspace: Uuid,
    pub(crate) topic: Topic,
    pub(crate) origin: Option<OriginSequence>,
    pub(crate) audience: EventAudience,
    pub(crate) update: Ephemeral,
    pub(crate) revision: u64,
}

type Roster = HashMap<Id, (PresenceMember, EventAudience)>;

struct State {
    roster: HashMap<Uuid, Roster>,
    sources: HashMap<(Uuid, Topic, Id), OriginSequence>,
    revision: u64,
}

/// A bounded in-process queue with no delivery retry or persistence.
pub(crate) struct EphemeralBus {
    state: Mutex<State>,
    tx: broadcast::Sender<Arc<Update>>,
}

impl Default for EphemeralBus {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                roster: HashMap::new(),
                sources: HashMap::new(),
                revision: 0,
            }),
            tx: broadcast::channel(BUS_FRAMES).0,
        }
    }
}

impl EphemeralBus {
    /// Start receiving concurrent updates before taking any presence snapshots.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<Arc<Update>> {
        self.tx.subscribe()
    }

    /// The roster and its last included revision come from one critical section.
    pub(crate) fn snapshot(&self, scope: &WorkspaceScope) -> Result<(u64, Roster), EphemeralError> {
        let state = self.state.lock().map_err(|_| EphemeralError::Unavailable)?;
        Ok((
            state.revision,
            state.roster.get(&scope.id()).cloned().unwrap_or_default(),
        ))
    }

    /// Stamp a source sequence before any local or peer send can be dropped.
    pub(crate) fn publish(
        &self,
        scope: &WorkspaceScope,
        topic: Topic,
        producer_key: Id,
        audience: EventAudience,
        update: Ephemeral,
    ) -> Result<OriginSequence, EphemeralError> {
        validate_update(&topic, &audience, &update)?;
        let workspace = scope.id();
        let mut state = self.state.lock().map_err(|_| EphemeralError::Unavailable)?;
        let key = (workspace, topic.clone(), producer_key);
        if state.sources.len() == MAX_ACTIVE_SOURCES && !state.sources.contains_key(&key) {
            state.sources.clear();
        }
        let source = state
            .sources
            .entry(key.clone())
            .or_insert_with(OriginSequence::new);
        if let Ephemeral::StreamStart { run_id, .. } = &update {
            source.run =
                Some(Uuid::parse_str(run_id.as_str()).map_err(|_| EphemeralError::WrongTopic)?);
        }
        let origin = source.next();
        if matches!(
            update,
            Ephemeral::StreamEnd
                | Ephemeral::StreamFailed
                | Ephemeral::Typing {
                    is_typing: false,
                    ..
                }
        ) {
            state.sources.remove(&key);
        }
        self.send_update(workspace, topic, audience, update, origin);
        Ok(origin)
    }

    /// Reuse the originating process's sequence so a lost relay packet leaves
    /// a visible hole when a later update from this source arrives.
    pub(crate) fn publish_forwarded(
        &self,
        scope: &WorkspaceScope,
        topic: Topic,
        audience: EventAudience,
        update: Ephemeral,
        origin: OriginSequence,
    ) -> Result<(), EphemeralError> {
        validate_update(&topic, &audience, &update)?;
        if let Ephemeral::StreamStart { run_id, .. } = &update
            && origin
                .run
                .is_none_or(|run| Uuid::parse_str(run_id.as_str()).ok() != Some(run))
        {
            return Err(EphemeralError::WrongTopic);
        }
        if origin.number == 0 {
            return Err(EphemeralError::WrongTopic);
        }
        self.send_update(scope.id(), topic, audience, update, origin);
        Ok(())
    }

    fn send_update(
        &self,
        workspace: Uuid,
        topic: Topic,
        audience: EventAudience,
        update: Ephemeral,
        origin: OriginSequence,
    ) {
        let _ = self.tx.send(Arc::new(Update {
            workspace,
            topic,
            origin: Some(origin),
            audience,
            update,
            revision: 0,
        }));
    }

    /// Mutate the in-memory roster and publish its ordered change together.
    pub(crate) fn presence(
        &self,
        scope: &WorkspaceScope,
        change: PresenceChange,
    ) -> Result<(), EphemeralError> {
        let workspace = scope.id();
        let mut state = self.state.lock().map_err(|_| EphemeralError::Unavailable)?;
        let roster = state.roster.entry(workspace).or_default();
        let (update, audience) = match change {
            PresenceChange::Upsert { member, audience } => {
                if roster
                    .get(&member.user_id)
                    .is_some_and(|(current, current_audience)| {
                        current.name == member.name
                            && current.presence == member.presence
                            && current_audience == &audience
                    })
                {
                    return Ok(());
                }
                let update = Ephemeral::PresenceUpsert {
                    member: member.clone(),
                };
                if encoded_bytes(&update)? > MAX_PRESENCE_MEMBER_BYTES {
                    return Err(EphemeralError::TooLarge);
                }
                if roster.len() >= MAX_PRESENCE_MEMBERS && !roster.contains_key(&member.user_id) {
                    return Err(EphemeralError::PresenceCapacity);
                }
                roster.insert(member.user_id.clone(), (member, audience.clone()));
                (update, audience)
            }
            PresenceChange::Remove { user_id } => {
                let Some((_, audience)) = roster.remove(&user_id) else {
                    return Ok(());
                };
                (Ephemeral::PresenceRemove { user_id }, audience)
            }
        };
        if roster.is_empty() {
            state.roster.remove(&workspace);
        }
        state.revision = state
            .revision
            .checked_add(1)
            .ok_or(EphemeralError::Unavailable)?;
        let _ = self.tx.send(Arc::new(Update {
            workspace,
            topic: Topic::WorkspacePresence,
            origin: None,
            audience,
            update,
            revision: state.revision,
        }));
        Ok(())
    }
}

/// Verify that the trusted producer used the right side channel and bounded
/// the payload before data enters shared memory or a forwarding queue.
fn validate_update(
    topic: &Topic,
    audience: &EventAudience,
    update: &Ephemeral,
) -> Result<(), EphemeralError> {
    match (topic, update) {
        (
            Topic::ChatReplyStream { channel_id },
            Ephemeral::StreamStart { .. }
            | Ephemeral::TextStart { .. }
            | Ephemeral::TextDelta { .. }
            | Ephemeral::TextEnd { .. }
            | Ephemeral::ReasoningDelta { .. }
            | Ephemeral::StreamEnd
            | Ephemeral::StreamFailed,
        )
        | (Topic::ChatTyping { channel_id }, Ephemeral::Typing { .. })
            if matches!(audience, EventAudience::Channel { channel_id: audience } if audience == channel_id) =>
            {}
        (Topic::ComputerFrame { .. }, Ephemeral::FrameReady { .. }) => {}
        _ => return Err(EphemeralError::WrongTopic),
    }
    if encoded_bytes(update)? > UPDATE_BYTES {
        return Err(EphemeralError::TooLarge);
    }
    Ok(())
}

fn encoded_bytes(update: &Ephemeral) -> Result<usize, EphemeralError> {
    serde_json::to_vec(update)
        .map(|bytes| bytes.len())
        .map_err(|_| EphemeralError::Unavailable)
}
