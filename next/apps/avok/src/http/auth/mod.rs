//! Authentication and path-workspace authorization shared by API areas.

mod principal;
mod workspace;

pub use principal::{Authentication, Identity, Principal};
pub use workspace::AuthorizedWorkspace;

pub(crate) use principal::SESSION_USER_KEY;
