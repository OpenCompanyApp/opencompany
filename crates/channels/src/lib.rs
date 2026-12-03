//! Channel wire protocols. The caller owns connection selection, authorization,
//! durable receipts, retries, and all workspace-side effects.

mod content;
mod events;

pub use content::*;
pub use events::*;

use std::time::Duration;

use async_trait::async_trait;
use thiserror::Error;

#[cfg(feature = "discord")]
pub mod discord;
#[cfg(feature = "slack")]
pub mod slack;
#[cfg(feature = "telegram")]
pub mod telegram;

/// How a platform represents conversation subdivisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Threads {
    None,
    Replies,
    Topics,
}

/// Formatting syntax advertised to composition clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Plain,
    Markdown,
    SlackMrkdwn,
    DiscordMarkdown,
    TeamsMarkdown,
    GoogleChat,
    TelegramHtml,
}

/// How an adapter transports incremental output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Streaming {
    None,
    /// Repeated updates with a stable application-assigned draft key.
    EphemeralDraft,
    /// Separate start, append and finish calls on a provider-assigned stream.
    NativeStream,
}

/// Provider file limits in bytes. An omitted limit means no published bound.
/// A caller can impose lower workspace limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileLimits {
    pub upload: Option<u64>,
    pub download: Option<u64>,
}

/// Connection features. Adapters can further restrict an operation by destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub send: bool,
    pub threads: Threads,
    pub edit: bool,
    pub delete: bool,
    pub typing: bool,
    pub buttons: bool,
    pub dialect: Dialect,
    /// Provider text limit after formatting has been parsed.
    pub max_text: Option<usize>,
    pub max_caption: Option<usize>,
    pub upload_files: bool,
    pub download_files: bool,
    pub files: FileLimits,
    pub streaming: Streaming,
}

/// A platform-independent operation on the selected connection.
pub enum Outbound<'a> {
    Send {
        to: &'a Destination,
        content: &'a Content,
        options: SendOptions<'a>,
    },
    Edit {
        message: &'a MessageRef,
        content: &'a Content,
    },
    Delete {
        message: &'a MessageRef,
    },
    Typing {
        to: &'a Destination,
    },
    Upload {
        to: &'a Destination,
        file: Upload<'a>,
        caption: Option<&'a RichText>,
        options: SendOptions<'a>,
    },
    /// Application-owned stream ID for Start/Draft, provider-owned ID after Start.
    Stream {
        to: &'a Destination,
        id: &'a str,
        phase: StreamPhase,
        text: &'a RichText,
    },
    /// Acknowledge a received interaction after the caller has accepted it.
    Acknowledge {
        interaction_id: &'a str,
        text: Option<&'a str>,
    },
}

/// A stream's lifecycle. Draft updates can be repeated or abandoned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamPhase {
    Draft,
    Start,
    Append,
    Finish,
}

/// An upload from authorized workspace bytes or an opaque reference on this connection.
pub enum Upload<'a> {
    Bytes { name: &'a str, data: &'a [u8] },
    Existing(&'a FileRef),
}

/// Delivery hints used by providers that can honor them.
#[derive(Clone, Copy, Debug, Default)]
pub struct SendOptions<'a> {
    pub reply_to: Option<&'a str>,
    pub silent: bool,
    pub show_link_preview: bool,
}

/// The provider reference returned after a successful operation.
#[derive(Debug, PartialEq, Eq)]
pub enum Delivered {
    Message(MessageRef),
    Stream(String),
    Done,
}

/// Secret-safe failure classification. Queue backoff and retry policy are caller-owned.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("channel authentication failed")]
    Unauthorized,
    #[error("invalid channel request: {0}")]
    Invalid(&'static str),
    #[error("channel operation is unsupported: {0}")]
    Unsupported(&'static str),
    #[error("channel rate limit reached (retry after {retry_after:?})")]
    RateLimited { retry_after: Option<Duration> },
    #[error("channel provider rejected the request ({code})")]
    Rejected { code: u16 },
    #[error("channel provider transport failed")]
    Transport,
    #[error("invalid response from channel provider")]
    InvalidResponse,
}

/// Object-safe interface for a configured, single-connection adapter. Store
/// opaque IDs under that connection's namespace. Authenticated wire actors never
/// imply OpenCompany workspace membership or permission to apply an action.
#[async_trait]
pub trait Adapter: Send + Sync {
    fn capabilities(&self) -> Capabilities;

    /// Authenticate the original bytes and headers before parsing or accepting
    /// any event. Key discovery and caching for JWT providers belong here.
    async fn verify_and_parse(&self, request: Webhook<'_>) -> Result<Inbound, Error>;

    /// Convert model content to the selected platform's dialect without I/O.
    fn render(&self, text: &RichText) -> String;

    /// Issue one platform operation. Explicit provider backoff is returned to the queue.
    async fn deliver(&self, operation: Outbound<'_>) -> Result<Delivered, Error>;

    /// Resolve/download an authenticated provider file reference up to the caller's byte cap.
    async fn download(&self, _file: &FileRef, _max_bytes: u64) -> Result<Vec<u8>, Error> {
        Err(Error::Unsupported("download"))
    }
}

#[cfg(feature = "google-chat")]
pub mod google_chat;

#[cfg(feature = "teams")]
pub mod teams;

#[cfg(any(feature = "teams", feature = "google-chat"))]
#[path = "teams/http.rs"]
mod connector_http;

#[cfg(any(feature = "teams", feature = "google-chat"))]
#[path = "teams/jwt.rs"]
mod connector_jwt;
