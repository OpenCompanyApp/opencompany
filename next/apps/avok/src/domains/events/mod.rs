//! Transactional workspace event log. Producers supply trusted routing metadata
//! and explicitly separate private event data from the public summary.

mod envelope;
mod ephemeral;
pub(crate) mod gateway;
pub(crate) mod peer;
mod replay;

pub use ephemeral::{EphemeralError, PresenceChange};
pub use gateway::Gateway;
pub use replay::{AccessLoss, Decision, ReplayError, StreamAuthorization, replay};

pub use envelope::{Causality, EventAudience, EventEnvelope, EventRoute};
pub use opencompany_stream::{Actor, ActorType};

use laravel::str::Uuid;
use opencompany_stream::Cursor;
use std::fmt;

use crate::models::workspace_scope::{WorkspaceScope, WorkspaceTransaction, event_store};

/// A durable event's identity and position. A deduplicated write returns the
/// original identity and position. The result becomes durable on caller commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AppendedEvent {
    pub id: Uuid,
    pub cursor: Cursor,
    /// Whether this transaction inserted the event or replayed its key.
    pub inserted: bool,
}

/// A refused causality hop. Abort the work that would extend this chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CausalityDepthExceeded {
    pub max_depth: u32,
}

impl fmt::Display for CausalityDepthExceeded {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            out,
            "Causality depth limit reached ({}). This chain stops here.",
            self.max_depth
        )
    }
}

impl std::error::Error for CausalityDepthExceeded {}

/// Writes event envelopes and enforces the common limit used by events, routines
/// and delegations. Routing, authorization and trigger evaluation happen outside it.
#[derive(Clone, Copy, Debug)]
pub struct EventLog {
    max_depth: u32,
}

impl Default for EventLog {
    fn default() -> Self {
        Self::new(3)
    }
}

impl EventLog {
    /// Set the configured hop limit, clamped to at least one.
    pub const fn new(max_depth: u32) -> Self {
        Self {
            max_depth: if max_depth == 0 { 1 } else { max_depth },
        }
    }

    /// Load the shared events configuration for this application.
    pub fn from_env(env: &laravel::config::Env) -> Self {
        Self::new(
            env.get::<i64>("EVENTS_MAX_DEPTH")
                .unwrap_or(3)
                .clamp(1, i64::from(u32::MAX)) as u32,
        )
    }

    /// Append inside the caller's PostgreSQL transaction, which must also hold
    /// the associated domain writes. A rollback removes the entry, rewinds the
    /// position and suppresses its notification. The caller owns commit and retry.
    pub async fn append(
        &self,
        scope: &WorkspaceScope,
        envelope: EventEnvelope,
        tx: &mut WorkspaceTransaction<'_>,
    ) -> laravel::Result<AppendedEvent> {
        self.check_depth(envelope.causality.depth())
            .map_err(|error| {
                laravel::Error::new(laravel::http::StatusCode::UNPROCESSABLE_ENTITY, error)
            })?;
        event_store::append(scope, envelope, tx).await
    }

    /// Append through the active Laravel workspace transaction. A nested
    /// savepoint protects the caller from partial appends. Without a caller's
    /// transaction the write is refused before any event data is persisted.
    pub async fn append_current(
        &self,
        scope: &WorkspaceScope,
        envelope: EventEnvelope,
    ) -> laravel::Result<AppendedEvent> {
        event_store::in_caller_transaction(async |tx| self.append(scope, envelope, tx).await).await
    }

    fn check_depth(&self, depth: u32) -> Result<(), CausalityDepthExceeded> {
        if depth <= self.max_depth {
            Ok(())
        } else {
            Err(CausalityDepthExceeded {
                max_depth: self.max_depth,
            })
        }
    }
}
impl EventLog {
    /// Prune a retained prefix inside the maintenance transaction. A foreign
    /// generation or future position leaves state untouched and returns false.
    /// After commit the removed keys leave the log's deduplication window.
    pub async fn prune_through(
        &self,
        scope: &WorkspaceScope,
        through: Cursor,
        tx: &mut WorkspaceTransaction<'_>,
    ) -> laravel::Result<bool> {
        event_store::prune_through(scope, through, tx).await
    }

    /// Retire the existing cursor namespace on a rebuild or restore. The new
    /// fence and its history become visible only when the caller commits.
    pub async fn rotate_generation(
        &self,
        scope: &WorkspaceScope,
        tx: &mut WorkspaceTransaction<'_>,
    ) -> laravel::Result<Cursor> {
        event_store::rotate_generation(scope, tx).await
    }
}
