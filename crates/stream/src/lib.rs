//! Shared `opencompany.stream/v1` wire types and codecs for the gateway and clients.
//!
//! The crate validates wire shape and matches typed selectors. The app owns workspace
//! routing, authorization, event projection, and all transport and persistence state.

mod codec;
mod cursor;
mod frames;
mod topic;

pub use codec::*;
pub use cursor::{Cursor, InvalidCursor};
pub use frames::*;
pub use topic::{EventType, Id, InvalidName, Topic};

/// Protocol identifier announced in the first server frame.
pub const VERSION: &str = "opencompany.stream/v1";

/// WebSocket subprotocol token. HTTP token syntax excludes the slash in [VERSION].
pub const WEBSOCKET_SUBPROTOCOL: &str = "opencompany.stream.v1";

/// Generate the versioned JSON Schemas for both frame directions and replay pages.
///
/// Validation of cross-frame state (e.g. cursor scope and subscription lifecycle)
/// belongs to the gateway and clients.
pub fn schemas() -> [(&'static str, serde_json::Value); 3] {
    use schemars::{Schema, schema_for};

    let export = |schema: Schema| schema.to_value();
    [
        ("client", export(schema_for!(ClientFrame))),
        ("server", export(schema_for!(ServerFrame))),
        ("event-page", export(schema_for!(EventPage))),
    ]
}
