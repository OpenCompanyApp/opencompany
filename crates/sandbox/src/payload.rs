//! What runs inside the child.
//!
//! A payload is a plain function: arguments the supervisor wrote as JSON, the raw input
//! bytes, and the [`Limits`] it runs under. It returns a JSON value that the supervisor
//! hands back typed, or a [`PayloadError`]. Payloads never touch stdin, stdout or the
//! filesystem; the child entry owns the protocol descriptors, and on Linux the syscall
//! filter refuses every open, socket and exec anyway.
//!
//! The child looks payloads up by name in a [`Registry`]. The host binary builds the same
//! registry in both of its roles: the supervisor uses it to refuse unknown names before
//! spawning, and the child uses it to find the function to run after `exec`.

use crate::limits::Limits;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt;

/// Function executed in the sandboxed child. Must be a plain function pointer so the
/// registry stays `Copy` and needs no initialization order between the two roles.
pub type PayloadFn = fn(&Value, &[u8], &ChildContext) -> Result<Value, PayloadError>;

/// What the child tells a payload about its own confinement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChildContext {
    /// The limits the child applied before reading the input. A long-running payload
    /// checks `max_output_bytes` early instead of building a result it cannot send.
    pub limits: Limits,
}

/// A payload failure, carried back to the supervisor untouched.
///
/// `code` is a stable machine-readable name owned by the payload; `data` carries the
/// payload's own structured detail so the caller can rebuild its typed error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayloadError {
    /// Stable machine-readable name of the failure.
    pub code: String,
    /// Human-readable summary, already free of secrets.
    pub message: String,
    /// Structured detail in the payload's own shape.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub data: Value,
}

impl PayloadError {
    /// An error with no structured detail.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            data: Value::Null,
        }
    }

    /// The same error carrying structured detail.
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = data;
        self
    }
}

impl fmt::Display for PayloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PayloadError {}

/// Name of the built-in payload that only reports the child's isolation.
pub const PROBE_PAYLOAD: &str = "sandbox.probe";

fn probe(_args: &Value, _input: &[u8], _context: &ChildContext) -> Result<Value, PayloadError> {
    Ok(json!({ "sandbox_version": env!("CARGO_PKG_VERSION") }))
}

/// Named payloads a host makes available to the sandbox.
#[derive(Clone, Debug)]
pub struct Registry {
    payloads: BTreeMap<&'static str, Handler>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Handler {
    pub(crate) run: PayloadFn,
    pub(crate) threads: bool,
}

impl Registry {
    /// A registry that already contains [`PROBE_PAYLOAD`].
    pub fn new() -> Self {
        let mut registry = Self {
            payloads: BTreeMap::new(),
        };
        registry.register(PROBE_PAYLOAD, probe);
        registry
    }

    /// Adds a payload, replacing any earlier registration under the same name.
    pub fn register(&mut self, name: &'static str, payload: PayloadFn) -> &mut Self {
        self.payloads.insert(
            name,
            Handler {
                run: payload,
                threads: false,
            },
        );
        self
    }

    /// Opt a trusted payload into same-process POSIX threads. The filter
    /// keeps process creation, files, network and host access disabled.
    pub fn register_threaded(&mut self, name: &'static str, payload: PayloadFn) -> &mut Self {
        self.payloads.insert(
            name,
            Handler {
                run: payload,
                threads: true,
            },
        );
        self
    }

    /// Registered payload names in lexical order.
    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.payloads.keys().copied()
    }

    /// Whether a payload is registered under `name`.
    pub fn contains(&self, name: &str) -> bool {
        self.payloads.contains_key(name)
    }

    pub(crate) fn get(&self, name: &str) -> Option<Handler> {
        self.payloads.get(name).copied()
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn echo(args: &Value, _input: &[u8], _context: &ChildContext) -> Result<Value, PayloadError> {
        Ok(args.clone())
    }

    // The same registry object serves both roles, so lookups must work by plain name and
    // the built-in probe must always be present.
    #[test]
    fn registry_looks_up_by_name_and_always_offers_the_probe() {
        let mut registry = Registry::new();
        assert!(registry.contains(PROBE_PAYLOAD));
        assert!(!registry.contains("echo"));
        registry.register("echo", echo);
        let found = registry.get("echo").unwrap();
        assert!(!found.threads);
        assert_eq!(
            (found.run)(
                &json!({"a": 1}),
                &[],
                &ChildContext {
                    limits: Limits::default()
                }
            )
            .unwrap(),
            json!({"a": 1})
        );
        assert_eq!(
            registry.names().collect::<Vec<_>>(),
            vec!["echo", PROBE_PAYLOAD]
        );
    }

    #[test]
    fn payload_error_round_trips_and_hides_null_data() {
        let plain = PayloadError::new("bad", "something broke");
        let json = serde_json::to_string(&plain).unwrap();
        assert!(!json.contains("\"data\""), "{json}");
        assert_eq!(serde_json::from_str::<PayloadError>(&json).unwrap(), plain);
        let detailed = plain.with_data(json!({"limit": 3}));
        assert_eq!(
            serde_json::from_str::<PayloadError>(&serde_json::to_string(&detailed).unwrap())
                .unwrap(),
            detailed
        );
        assert_eq!(detailed.to_string(), "bad: something broke");
    }
}
