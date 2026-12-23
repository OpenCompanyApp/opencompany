//! Reviewed installation and tenant-root operations that need fixed SQL.
//!
//! Human accounts and presented credentials are resolved before a scope exists.
//! Membership discovery always binds the actor. Tenant projections and audit
//! writes take an authorized scope or a root created in the same transaction.

mod accounts;
mod credentials;
mod documents;
mod fixtures;
mod ingress;
mod invitations;
mod maintenance;
mod people;
mod workspaces;

pub(crate) use accounts::*;
pub(crate) use credentials::*;
pub(super) use documents::*;
pub(crate) use fixtures::*;
pub(crate) use ingress::*;
pub(crate) use invitations::*;
pub(crate) use maintenance::*;
pub(crate) use people::*;
pub(crate) use workspaces::*;

use laravel::db;

/// Classify a database uniqueness failure without returning private row details.
pub(crate) fn unique_violation(error: &laravel::Error) -> bool {
    db::is_unique_violation(error)
}

/// Detect relations that prevent deletion without leaking their contents.
pub(crate) fn foreign_key_violation(error: &laravel::Error) -> bool {
    db::is_foreign_key_violation(error)
}
