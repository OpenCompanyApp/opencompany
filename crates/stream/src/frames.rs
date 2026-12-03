//! Transport-independent stream frames and the filtered event-log envelope.

use std::{fmt, num::NonZeroU32, str::FromStr};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::{Cursor, EventType, Id, Topic};

/// A UTC RFC 3339 timestamp sent by the event log.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(try_from = "String")]
#[schemars(!try_from, rename = "StreamTimestamp")]
pub struct Timestamp(
    #[schemars(regex(
        pattern = "^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\\.[0-9]{1,9})?Z$"
    ))]
    String,
);

/// An event timestamp was invalid or outside the v1 UTC syntax.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidTimestamp;

impl fmt::Display for InvalidTimestamp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("expected an RFC 3339 UTC timestamp")
    }
}

impl std::error::Error for InvalidTimestamp {}

impl Timestamp {
    /// Borrow the UTC wire representation.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn validate(value: &str) -> Result<(), InvalidTimestamp> {
        // Check the wire spelling, then let the date parser validate calendar values.
        let utc = value.strip_suffix('Z').ok_or(InvalidTimestamp)?;
        let (date_time, fraction) = utc
            .split_once('.')
            .map_or((utc, None), |(date_time, fraction)| {
                (date_time, Some(fraction))
            });
        if date_time.len() != 19
            || date_time.as_bytes()[10] != b'T'
            || fraction.is_some_and(|part| {
                part.is_empty() || part.len() > 9 || !part.bytes().all(|b| b.is_ascii_digit())
            })
        {
            return Err(InvalidTimestamp);
        }
        OffsetDateTime::parse(value, &Rfc3339).map_err(|_| InvalidTimestamp)?;
        Ok(())
    }
}

impl FromStr for Timestamp {
    type Err = InvalidTimestamp;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }
}

impl TryFrom<String> for Timestamp {
    type Error = InvalidTimestamp;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::validate(&value)?;
        Ok(Self(value))
    }
}

/// Authenticated or system-stamped kind of principal that caused an event.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorType {
    Human,
    Agent,
    Connection,
    System,
    FormVisitor,
    Host,
}

/// Public projection of the event actor, with identity where disclosure is allowed.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub struct Actor {
    #[serde(rename = "type")]
    pub kind: ActorType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Id>,
}

/// The workspace log envelope as delivered after authorization and field projection.
///
/// Payload is untrusted JSON. Topic routing, actor identity and causality are stamped by
/// the app. A projected event may omit references or payload that the subscriber cannot see.
#[derive(Clone, Debug, Deserialize, PartialEq, JsonSchema, Serialize)]
pub struct EventEnvelope {
    pub id: Id,
    pub workspace_id: Id,
    #[serde(rename = "type")]
    pub event_type: EventType,
    pub source: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub actor: Actor,
    pub occurred_at: Timestamp,
    pub recorded_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
    pub causality_id: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_event_id: Option<Id>,
    #[schemars(range(max = 4294967295.0))]
    pub depth: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Id>,
}

/// One durable replay result from the authorized events API.
#[derive(Clone, Debug, Deserialize, PartialEq, JsonSchema, Serialize)]
pub struct EventEntry {
    pub cursor: Cursor,
    pub event: EventEnvelope,
}

/// Nullable next-page token. The replay schema always includes this member.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(transparent)]
pub struct NextCursor(pub Option<Cursor>);

/// Replay pagination through a fixed subscribe fence.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub struct EventPageMeta {
    /// Exclusive start for the next page. Null means the fence has been reached.
    pub next_cursor: NextCursor,
    /// Replay is forward-only. This field is always null.
    pub prev_cursor: (),
    /// Whether another page remains through the requested fence.
    pub has_more: bool,
    /// The inclusive fence used by this replay.
    pub through: Cursor,
}

/// A page of ordered, authorized entries. Replay ends when has_more is false.
#[derive(Clone, Debug, Deserialize, PartialEq, JsonSchema, Serialize)]
pub struct EventPage {
    pub data: Vec<EventEntry>,
    pub meta: EventPageMeta,
}

/// Advertised stream version.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub enum Protocol {
    #[serde(rename = "opencompany.stream/v1")]
    V1,
}

/// Client commands. For SSE, send these same JSON objects via the control POST.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientFrame {
    /// Register a topic under a connection-local subscription ID.
    Subscribe {
        subscription_id: Id,
        topic: Topic,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<Cursor>,
    },
    /// Remove a subscription by its connection-local ID.
    Unsubscribe { subscription_id: Id },
    /// Return the outstanding application heartbeat nonce.
    Pong { nonce: Id },
}

/// A member visible in an authorized presence projection.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
pub struct PresenceMember {
    pub user_id: Id,
    pub name: String,
    pub presence: Id,
}

/// A single ephemeral update. These values never participate in log replay.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Ephemeral {
    /// Start a temporary agent reply identified by its run.
    StreamStart { run_id: Id, agent_id: Id },
    /// Open a display segment in the reply.
    TextStart { segment_id: Id },
    /// Append UTF-8 text to an open display segment.
    TextDelta { segment_id: Id, delta: String },
    /// Close a display segment.
    TextEnd { segment_id: Id },
    /// Append a display-safe reasoning summary to a segment.
    ReasoningDelta { segment_id: Id, delta: String },
    /// Close a successful reply preview. The durable message remains authoritative.
    StreamEnd,
    /// Close a failed reply preview. The durable run supplies committed failure details.
    StreamFailed,
    /// Replace the current typing indicator for this user.
    Typing {
        user_id: Id,
        user_name: String,
        is_typing: bool,
    },
    /// A page of the replacement presence roster on subscription.
    PresenceSnapshot {
        members: Vec<PresenceMember>,
        complete: bool,
    },
    /// Add or replace the visible presence entry for a member.
    PresenceUpsert { member: PresenceMember },
    /// Remove a member from the presence roster.
    PresenceRemove { user_id: Id },
    /// A frame is available through the authorized computer session API.
    FrameReady { frame_id: Id },
}

/// Stable error codes. Human-readable messages carry no raw input or private metadata.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    UnsupportedVersion,
    InvalidFrame,
    FrameTooLarge,
    Unauthorized,
    Forbidden,
    InvalidCursor,
    CursorExpired,
    DuplicateSubscription,
    UnknownSubscription,
    SubscriptionLimit,
    RateLimited,
    SlowConsumer,
    Gap,
    HeartbeatTimeout,
    Unavailable,
}

/// Machine-readable recovery action accompanying a protocol error.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryAction {
    None,
    RefreshCredentials,
    Reconnect,
    Resnapshot,
    UpgradeClient,
}

/// Frames sent by the gateway. The subscription ID correlates independent delivery lanes.
#[derive(Clone, Debug, Deserialize, PartialEq, JsonSchema, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerFrame {
    /// Announces the selected protocol, authenticated workspace, and live connection ID.
    Hello {
        protocol: Protocol,
        workspace_id: Id,
        connection_id: Id,
        #[schemars(range(max = 4294967295.0))]
        heartbeat_interval_ms: NonZeroU32,
        #[schemars(range(max = 4294967295.0))]
        heartbeat_timeout_ms: NonZeroU32,
    },
    /// Confirms a subscription. Durable subscriptions always carry a fence.
    Subscribed {
        subscription_id: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        through: Option<Cursor>,
    },
    /// Confirms the lane has been removed.
    Unsubscribed { subscription_id: Id },
    /// One readable event assigned to a durable subscription.
    Event {
        subscription_id: Id,
        cursor: Cursor,
        event: Box<EventEnvelope>,
    },
    /// The durable lane has delivered all readable matches through this position.
    Checkpoint { subscription_id: Id, cursor: Cursor },
    /// A best-effort update from a single ephemeral stream. Sequences start at one.
    Ephemeral {
        subscription_id: Id,
        stream_id: Id,
        #[schemars(range(max = 4294967295.0))]
        seq: NonZeroU32,
        update: Ephemeral,
    },
    /// Application-level heartbeat, identical across WebSocket and SSE.
    Ping { nonce: Id },
    /// Terminal or recoverable error. A subscription ID scopes the error to a lane.
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subscription_id: Option<Id>,
        code: ErrorCode,
        message: String,
        action: RecoveryAction,
    },
}
