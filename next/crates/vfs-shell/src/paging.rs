//! Validation of decoded VFS paging payloads. Encryption belongs to the host.

use crate::ShellError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const CURSOR_VERSION: u8 = 1;

/// A decoded cursor is only state for a bounded continuation. It conveys no
/// permissions. A caller reauthorizes the operation on every page.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CursorPayload {
    version: u8,
    path: String,
    adapter: String,
    scope: String,
    state: Value,
    seen: u64,
}

/// All three binding fields must match the request before state can be used.
pub struct CursorBinding<'a> {
    /// Normalized virtual path or a shell-owned find query key.
    pub path: &'a str,
    /// Mount or shell adapter version identifier.
    pub adapter: &'a str,
    /// App-derived workspace and actor scope.
    pub scope: &'a str,
}

impl CursorPayload {
    /// Validate structure after the caller has authenticated and decoded the
    /// token. Accepts both JSON arrays and objects as adapter-owned state.
    pub fn decode(decoded: Value) -> Result<Self, ShellError> {
        let payload: Self = serde_json::from_value(decoded).map_err(|_| invalid_cursor())?;
        if payload.version != CURSOR_VERSION
            || payload.seen > i64::MAX as u64
            || !(payload.state.is_object() || payload.state.is_array())
        {
            return Err(invalid_cursor());
        }
        Ok(payload)
    }

    /// Build a continuation for the app to encrypt and authenticate.
    pub fn new(binding: &CursorBinding<'_>, state: Value, seen: u64) -> Result<Self, ShellError> {
        if seen > i64::MAX as u64 || !(state.is_object() || state.is_array()) {
            return Err(invalid_cursor());
        }
        Ok(Self {
            version: CURSOR_VERSION,
            path: binding.path.to_owned(),
            adapter: binding.adapter.to_owned(),
            scope: binding.scope.to_owned(),
            state,
            seen,
        })
    }

    /// Check the exact binding before returning any adapter state or counter.
    pub fn bind(&self, binding: &CursorBinding<'_>) -> Result<(&Value, u64), ShellError> {
        if self.path != binding.path
            || self.adapter != binding.adapter
            || self.scope != binding.scope
        {
            return Err(invalid_cursor());
        }
        Ok((&self.state, self.seen))
    }
}

pub(crate) fn invalid_cursor() -> ShellError {
    ShellError::new(
        "invalid_request",
        "cursor is invalid, expired, or belongs to another listing.",
        json!({ "field": "cursor" }),
    )
}
