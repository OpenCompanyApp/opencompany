//! Personal inbox and workspace search. The inbox records recipient-addressed
//! events and serves their mutable read state within the authorized workspace.

pub(crate) mod credentials;
mod inbox;
pub(crate) mod search;
pub(crate) mod verification;

pub(crate) use inbox::{InboxItem, project};
pub use inbox::{Notice, NoticeKind, publish};

/// Validate an opaque PHP-compatible account ID before it reaches PostgreSQL.
pub(crate) fn valid_id(id: &str) -> bool {
    (1..=255).contains(&id.chars().count()) && !id.contains('\0')
}
