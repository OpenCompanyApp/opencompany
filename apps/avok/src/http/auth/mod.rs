//! Authentication and path-workspace authorization shared by API areas.

pub(crate) mod browser;
pub(crate) mod device;
mod facts;
mod ledger;
pub use facts::{AuthorizationScopes, runtime_facts};
pub use ledger::AuthorizationLedger;
mod principal;
pub mod tokens;
mod workspace;

pub use principal::{Authentication, CredentialBinding, Identity, Principal};
pub use workspace::AuthorizedWorkspace;

pub(crate) use principal::SESSION_KEY;
