//! Stable error data emitted by the shell, without app or transport dependencies.

use serde::Serialize;
use serde_json::{Value, json};

/// An agent-facing VFS error with a stable machine code and structured context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShellError {
    /// Stable error code.
    pub code: &'static str,
    /// Exact diagnostic message.
    pub message: String,
    /// Optional context carried through to the tool envelope.
    pub context: Value,
}

impl ShellError {
    /// Create an invalid-request error with an empty context.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_request", message, json!([]))
    }

    /// Create an unsupported-feature error with an empty context.
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new("unsupported", message, json!([]))
    }

    /// Create a structured error for a request or filesystem failure.
    pub fn new(code: &'static str, message: impl Into<String>, context: Value) -> Self {
        Self {
            code,
            message: message.into(),
            context,
        }
    }

    /// Explain how to repair malformed input.
    pub(crate) fn hint(message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self::new("invalid_request", message, json!({ "hint": hint.into() }))
    }

    /// Explain an alternative for syntax outside the VFS command language.
    pub(crate) fn suggestion(message: impl Into<String>, suggestion: impl Into<String>) -> Self {
        Self::new(
            "unsupported",
            message,
            json!({ "suggestion": suggestion.into() }),
        )
    }
}

impl std::fmt::Display for ShellError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.message)
    }
}

impl std::error::Error for ShellError {}
