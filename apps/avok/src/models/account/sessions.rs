//! Safe projection of the framework's installation-wide web session store.

use serde::Serialize;

/// Device details safe to display to the account that owns the session. The
/// selector is a digest of the server-side session ID, never the ID or payload.
#[derive(Serialize, laravel::db::FromRow)]
pub(crate) struct SessionDevice {
    pub id: String,
    pub current: bool,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub last_activity_at: String,
}

pub(crate) use crate::models::global_tables::{active_account_sessions, revoke_account_session};
