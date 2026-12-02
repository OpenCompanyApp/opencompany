//! Deterministic workspace authorization.
//!
//! The engine checks known action, workspace boundary, hard-deny floor,
//! actor kind, action rule, then on-behalf-of intersection. Approval resolution
//! retains its historical boundary and reason order. The tool rule has its
//! own ordered gates: explicit deny, floor, control flow, principal, trigger,
//! scoped grant, agent rule, then preset.
//!
//! An agent never approves. A trigger never supplies consent for external
//! actions. An agent acting for a human cannot extend that human's access:
//! comparable actions are checked again for the human, and agent-only tools
//! require a current member (an admin for governance and exposure widening).
//!
//! Callers authenticate identities, load workspace-scoped facts, persist the
//! ledger, and enforce approvals and query scopes. This crate performs no I/O.

mod engine;
pub mod facts;
pub mod ledger;
pub mod policy;
pub mod vectors;

pub use engine::decide;
pub use facts::{Facts, Request};
pub use policy::{actions, audit_mode, policy_hash};

/// Policy version persisted with decisions. Bump when rules change.
pub const VERSION: &str = "2026-11-23.1";

/// Whether the caller can proceed, must stop, or must obtain human approval.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Allow,
    Deny,
    ApprovalRequired,
}

impl Effect {
    /// Returns the stable wire representation used in decisions and ledger rows.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::ApprovalRequired => "approval_required",
        }
    }
}

/// A decision includes a stable reason code and human-facing explanation.
/// The trace records rule evaluation and is for debugging and auditing.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct Decision {
    pub effect: Effect,
    pub reason_code: &'static str,
    pub reason: String,
    pub trace: Vec<String>,
    pub policy_version: &'static str,
}

/// Returns the SHA-256 digest in the historical lowercase hexadecimal format.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut output = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        for nibble in [byte >> 4, byte & 15] {
            let digit = if nibble < 10 {
                b'0' + nibble
            } else {
                b'a' + (nibble - 10)
            };
            output.push(char::from(digit));
        }
    }
    output
}
