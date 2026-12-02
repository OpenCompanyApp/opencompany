//! Trusted producer metadata and the envelope accepted by the event log.

use laravel::str::Uuid;
use opencompany_stream::{Actor, EventType, Id, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{CausalityDepthExceeded, EventLog};

/// A chain shared by events, routines, runs and agent delegations.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Causality {
    id: Uuid,
    depth: u32,
    parent_event_id: Option<Uuid>,
}

impl Causality {
    /// Start a new chain for an independent action.
    pub fn root() -> Self {
        Self::from_event(Uuid::new_v4(), 0, None)
    }

    /// Restore the chain from trusted stored metadata. To start work caused by
    /// an event, pass that event's own ID as the parent to the next hop.
    pub const fn from_event(id: Uuid, depth: u32, parent_event_id: Option<Uuid>) -> Self {
        Self {
            id,
            depth,
            parent_event_id,
        }
    }

    /// The stable root ID.
    pub const fn id(self) -> Uuid {
        self.id
    }

    /// Number of hops from the root.
    pub const fn depth(self) -> u32 {
        self.depth
    }

    /// The immediate parent event, if there is one.
    pub const fn parent_event_id(self) -> Option<Uuid> {
        self.parent_event_id
    }

    /// Advance the chain, preserving its last event link if none is supplied.
    pub fn next(
        self,
        log: &EventLog,
        parent_event_id: Option<Uuid>,
    ) -> Result<Self, CausalityDepthExceeded> {
        let depth = self.depth.checked_add(1).ok_or(CausalityDepthExceeded {
            max_depth: log.max_depth,
        })?;
        log.check_depth(depth)?;
        Ok(Self::from_event(
            self.id,
            depth,
            parent_event_id.or(self.parent_event_id),
        ))
    }
}

/// Governing scope recorded by the producer, including on deletion. Select
/// workspace visibility only for events readable by the entire workspace.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventAudience {
    Workspace,
    Space { space_id: Id },
    Channel { channel_id: Id },
    Recipient { user_id: Id },
    Internal,
}

/// Trusted record selectors for the specialized realtime feeds. The generic
/// workspace event topic uses the envelope's exact event type.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventRoute {
    Message { channel_id: Id },
    Task { task_id: Id },
    AgentStatus,
    Approval { approval_id: Id },
    Notification,
    Object,
    Run { run_id: Id },
    ChangeSet { change_set_id: Id },
}

/// New workspace log entry. The authorized scope supplies its workspace and the
/// repository assigns its event ID, cursor position and first recorded timestamp.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct EventEnvelope {
    pub event_type: EventType,
    pub source: Id,
    pub source_ref: Option<Id>,
    pub subject: Option<String>,
    pub actor: Actor,
    pub occurred_at: Option<Timestamp>,
    pub idempotency_key: Option<String>,
    pub payload: Option<Value>,
    /// Bounded, disclosure-safe data for readers of the declared audience.
    /// Additional private references belong in the durable payload.
    pub public_payload: Option<Value>,
    pub causality: Causality,
    pub run_id: Option<Uuid>,
    pub route: Option<EventRoute>,
    pub audience: EventAudience,
}

impl EventEnvelope {
    /// Start a new event in its own causality chain. Absent occurrence time
    /// defaults to the time of recording.
    pub fn new(event_type: EventType, source: Id, actor: Actor, audience: EventAudience) -> Self {
        Self {
            event_type,
            source,
            actor,
            audience,
            source_ref: None,
            subject: None,
            occurred_at: None,
            idempotency_key: None,
            payload: None,
            public_payload: None,
            causality: Causality::root(),
            run_id: None,
            route: None,
        }
    }
}
