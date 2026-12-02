//! Provider-neutral event envelopes. Routing IDs are opaque and connection-scoped.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Original request bytes for webhook signature verification, before decoding.
pub struct Webhook<'a> {
    pub method: &'a http::Method,
    pub headers: &'a http::HeaderMap,
    pub body: &'a [u8],
    pub received_at: i64,
}

/// Authenticated batch and immediate response. Persist events before returning
/// success, within the provider's deadline. A challenge can contain zero events.
#[derive(Debug)]
pub struct Inbound {
    pub events: Vec<Event>,
    pub response: http::Response<Vec<u8>>,
}

/// Destination routes can refer to a conversation or an opaque provider thread.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Destination {
    pub channel: String,
    pub thread: Option<String>,
    pub kind: ConversationKind,
}

/// Destination category for operations with chat-specific limitations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationKind {
    Direct,
    Group,
    Broadcast,
    Unknown,
}

/// Address of a delivered or received message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageRef {
    pub destination: Destination,
    pub id: String,
}

/// A provider-held attachment. Resolve it through the adapter before capture.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    pub kind: String,
    pub file_id: String,
    pub file_unique_id: Option<String>,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
}

/// Sender identity at the provider. Chat actors cover anonymous administrators.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    pub id: String,
    pub username: Option<String>,
    pub is_bot: bool,
    pub is_chat: bool,
}

/// Authenticated event submitted for durable deduplication and policy evaluation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Stable within the selected connection, including across provider retries.
    pub idempotency_key: String,
    pub actor: Option<Actor>,
    pub destination: Option<Destination>,
    pub provider_kind: String,
    pub kind: EventKind,
    /// Original provider object for platform-specific consumers and replay.
    pub payload: Value,
}

/// Authenticated message fields common to channel routing and attachment ingestion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub text: String,
    pub reply_to: Option<String>,
    pub media_group: Option<String>,
    pub files: Vec<FileRef>,
}

/// Reaction identifiers are opaque for custom emoji or paid reactions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionCount {
    pub reaction: String,
    pub count: u64,
}

/// Normalised semantics. Provider-defined events remain available for dedicated
/// handlers, with stable IDs and original payloads for receipt/replay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventKind {
    Message {
        message: Message,
    },
    Edit {
        message: Message,
    },
    File {
        message: Message,
    },
    Delete {
        message_ids: Vec<String>,
    },
    Command {
        name: String,
        addressed_to: Option<String>,
        argument: String,
        message: Message,
    },
    Button {
        interaction_id: String,
        action: Option<String>,
        message_id: Option<String>,
        inline_message_id: Option<String>,
    },
    Reaction {
        message_id: String,
        added: Vec<String>,
        removed: Vec<String>,
        counts: Vec<ReactionCount>,
    },
    MemberChange {
        member_id: String,
        old_status: Option<String>,
        new_status: String,
        own_bot: bool,
    },
    ThreadChange {
        action: ThreadAction,
        title: Option<String>,
    },
    Provider,
}

/// Lifecycle events from a native topic or thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadAction {
    Created,
    Edited,
    Closed,
    Reopened,
    Hidden,
    Unhidden,
}
