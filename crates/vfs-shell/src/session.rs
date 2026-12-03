//! Serializable shell state owned by the caller.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// State for one agent/run. The app owns persistence, workspace binding,
/// history sanitization, and retention.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Session {
    /// Effective virtual working directory.
    pub cwd: String,
    /// Saved parameter values.
    pub variables: BTreeMap<String, Variable>,
    /// Function definitions as inert shell source.
    pub functions: BTreeMap<String, String>,
    /// Alias definitions as inert shell source.
    pub aliases: BTreeMap<String, String>,
    /// Last completed command status.
    pub last_status: u8,
    /// Execution options persisted for the full grammar.
    pub options: SessionOptions,
    /// History entries the host has sanitized for persistence.
    pub history: Vec<String>,
}

impl Session {
    /// Create a fresh session with this starting working directory.
    pub fn new(cwd: &str) -> Self {
        Self {
            cwd: crate::normalize_path(cwd, "/"),
            ..Self::default()
        }
    }
}

impl Default for Session {
    fn default() -> Self {
        Self {
            cwd: "/".into(),
            variables: BTreeMap::new(),
            functions: BTreeMap::new(),
            aliases: BTreeMap::new(),
            last_status: 0,
            options: SessionOptions::default(),
            history: Vec::new(),
        }
    }
}

/// A parameter and its export flag.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Variable {
    /// Stored parameter value.
    pub value: String,
    /// Include in the virtual command environment.
    pub exported: bool,
}

/// Opt-in status semantics reserved for the full grammar.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct SessionOptions {
    /// Stop at an unhandled nonzero command exit status.
    pub errexit: bool,
    /// Use the rightmost nonzero pipeline status, when one exists.
    pub pipefail: bool,
}
