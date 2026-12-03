//! JSON text WebSocket frames and canonical single-event SSE records.

use std::fmt;

use serde::{Serialize, de::DeserializeOwned};

use crate::{ClientFrame, ServerFrame};

/// Max UTF-8 JSON bytes per client command (WS or control POST).
pub const MAX_CLIENT_BYTES: usize = 8 * 1024;

/// Max UTF-8 JSON bytes per server frame, before SSE framing.
pub const MAX_SERVER_BYTES: usize = 64 * 1024;

const SSE_PREFIX: &str = "event: oc_stream\ndata: ";
const SSE_SUFFIX: &str = "\n\n";

/// Wire data could not be decoded or encoded as one bounded frame.
#[derive(Debug)]
pub enum WireError {
    TooLarge,
    InvalidSse,
    Json(serde_json::Error),
}

impl fmt::Display for WireError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Parser details can contain untrusted or private input. Avoid echoing them.
        formatter.write_str(match self {
            Self::TooLarge => "stream frame exceeds byte limit",
            Self::InvalidSse => "invalid stream SSE record",
            Self::Json(_) => "invalid stream JSON frame",
        })
    }
}

impl std::error::Error for WireError {}

impl From<serde_json::Error> for WireError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

/// Encode a client frame as one compact JSON text message.
pub fn encode_client(frame: &ClientFrame) -> Result<String, WireError> {
    encode(frame, MAX_CLIENT_BYTES)
}

/// Decode one client JSON message after the transport has checked UTF-8 and assembled it.
pub fn decode_client(text: &str) -> Result<ClientFrame, WireError> {
    decode(text, MAX_CLIENT_BYTES)
}

/// Encode a server frame as one compact JSON text message.
pub fn encode_server(frame: &ServerFrame) -> Result<String, WireError> {
    encode(frame, MAX_SERVER_BYTES)
}

/// Decode one server JSON text message or the data extracted by an SSE stream parser.
pub fn decode_server(text: &str) -> Result<ServerFrame, WireError> {
    decode(text, MAX_SERVER_BYTES)
}

/// Encode one SSE record. Event IDs are deliberately absent because cursors are per subscription.
pub fn encode_sse_event(frame: &ServerFrame) -> Result<String, WireError> {
    let json = encode_server(frame)?;
    Ok(format!("{SSE_PREFIX}{json}{SSE_SUFFIX}"))
}

/// Decode one complete canonical SSE record with LF or CRLF line endings.
///
/// Streaming clients should use their SSE parser to assemble records and pass event data
/// to [decode_server]. This helper takes one bounded record and rejects concatenated input.
pub fn decode_sse_event(record: &str) -> Result<ServerFrame, WireError> {
    let data = record
        .strip_prefix(SSE_PREFIX)
        .and_then(|value| value.strip_suffix(SSE_SUFFIX))
        .or_else(|| {
            record
                .strip_prefix("event: oc_stream\r\ndata: ")
                .and_then(|value| value.strip_suffix("\r\n\r\n"))
        })
        .filter(|data| !data.contains(['\n', '\r']))
        .ok_or(WireError::InvalidSse)?;
    decode_server(data)
}

fn encode(frame: &impl Serialize, limit: usize) -> Result<String, WireError> {
    let text = serde_json::to_string(frame)?;
    check_size(&text, limit)?;
    Ok(text)
}

fn decode<T: DeserializeOwned>(text: &str, limit: usize) -> Result<T, WireError> {
    check_size(text, limit)?;
    Ok(serde_json::from_str(text)?)
}

fn check_size(text: &str, limit: usize) -> Result<(), WireError> {
    if text.len() > limit {
        return Err(WireError::TooLarge);
    }
    Ok(())
}
