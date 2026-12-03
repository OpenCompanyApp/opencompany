//! Shared routing, cursor validation and read-time projection for replay and live lanes.

use opencompany_stream::{
    Cursor, EventEntry, EventEnvelope, EventPage, EventPageMeta, NextCursor, Topic,
};
use std::future::Future;
use std::pin::Pin;

use super::{EventAudience, EventRoute};
use crate::models::workspace_scope::{
    WorkspaceScope,
    event_store::{self, LogState, StoredEvent},
};

/// Results from refreshing the opening credential and its workspace authorization.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessLoss {
    Unauthenticated,
    Forbidden,
    Unavailable,
}

/// A boxed policy result for transport-neutral dispatch.
pub type Decision<'a, T> = Pin<Box<dyn Future<Output = Result<T, AccessLoss>> + Send + 'a>>;

/// Connection-specific adapter to the API authorization engine. The gateway
/// never infers access from a cursor, topic selector, payload or cached grant.
pub trait StreamAuthorization: Send + Sync {
    /// Expose adapter identity for a type-safe credential comparison.
    fn as_any(&self) -> &dyn std::any::Any;
    /// Compare the actual opening session or token without exposing secrets.
    fn same_credential(&self, other: &dyn StreamAuthorization) -> bool;
    /// Refresh the opening credential and workspace read access.
    fn revalidate(&self) -> Decision<'_, ()>;
    /// Check the current visible target of an exact or broad subscription.
    fn topic<'a>(&'a self, topic: &'a Topic) -> Decision<'a, bool>;
    /// Check the governing scope recorded by a producer. Use current policy,
    /// including when delivering an event for a deleted object.
    fn audience<'a>(&'a self, audience: &'a EventAudience) -> Decision<'a, bool>;
}

/// Public failure categories shared by replay and subscription fences.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplayError {
    InvalidCursor,
    CursorExpired,
    Forbidden,
    Access(AccessLoss),
    Unavailable,
}

impl From<AccessLoss> for ReplayError {
    fn from(error: AccessLoss) -> Self {
        Self::Access(error)
    }
}

/// Validate a position against the current workspace's history and retention.
/// A namespace recognized only in this workspace's retired history has expired.
pub(crate) async fn validate(
    scope: &WorkspaceScope,
    state: LogState,
    cursor: Cursor,
) -> Result<(), ReplayError> {
    if cursor.namespace() != state.high.namespace() {
        let retired = event_store::retired(scope, cursor.namespace())
            .await
            .map_err(|_| ReplayError::Unavailable)?;
        return Err(if retired {
            ReplayError::CursorExpired
        } else {
            ReplayError::InvalidCursor
        });
    }
    if cursor.position() > state.high.position() {
        return Err(ReplayError::InvalidCursor);
    }
    if cursor.position() < state.floor {
        return Err(ReplayError::CursorExpired);
    }
    Ok(())
}

impl EventRoute {
    /// Derive the specialized route from trusted metadata, independent of payload.
    fn topic(&self) -> Topic {
        match self {
            Self::Message { channel_id } => Topic::ChatMessageCreated {
                channel_id: channel_id.clone(),
            },
            Self::Task { task_id } => Topic::TaskUpdated {
                task_id: Some(task_id.clone()),
            },
            Self::AgentStatus => Topic::AgentStatusUpdated,
            Self::Approval { approval_id } => Topic::ApprovalUpdated {
                approval_id: Some(approval_id.clone()),
            },
            Self::Notification => Topic::NotificationCreated,
            Self::Object => Topic::ObjectChanged,
            Self::Run { run_id } => Topic::RunUpdated {
                run_id: run_id.clone(),
            },
            Self::ChangeSet { change_set_id } => Topic::ChangeSetUpdated {
                change_set_id: change_set_id.clone(),
            },
        }
    }
}

impl StoredEvent {
    /// A generic lane matches an exact type even when there is no specialized route.
    pub(crate) fn matches(&self, topic: &Topic) -> bool {
        match topic {
            Topic::WorkspaceEvent { event_type } => event_type == &self.event.event_type,
            _ => self
                .route
                .as_ref()
                .is_some_and(|route| topic.matches(&route.topic())),
        }
    }

    /// A removal may outlive the target row. Its governing audience is the
    /// authoritative subject for a previously installed lane.
    pub(crate) fn removes_target(&self) -> bool {
        self.event.event_type.as_str().ends_with(".deleted")
            || self.event.event_type.as_str().ends_with(".trashed")
    }

    /// Filter with current authorization, including when a broad lane is used.
    /// The stored summary is explicitly for this audience. Private payloads,
    /// causality parent links and external dedupe keys never reach this adapter.
    pub(crate) async fn project(
        &self,
        auth: &dyn StreamAuthorization,
    ) -> Result<Option<EventEnvelope>, AccessLoss> {
        auth.revalidate().await?;
        if !auth.audience(&self.audience).await? {
            return Ok(None);
        }
        // A message or notification may never use a weaker audience even if
        // a producer stamps incorrect metadata.
        match &self.route {
            Some(EventRoute::Message { channel_id }) if !matches!(&self.audience, EventAudience::Channel { channel_id: audience } if audience == channel_id) =>
            {
                return Ok(None);
            }
            Some(EventRoute::Notification)
                if !matches!(self.audience, EventAudience::Recipient { .. }) =>
            {
                return Ok(None);
            }
            _ => {}
        }
        if self.event.event_type.as_str() == "notification.created"
            && !matches!(self.audience, EventAudience::Recipient { .. })
        {
            return Ok(None);
        }
        if self.event.event_type.as_str() == "message.posted"
            && !matches!(self.audience, EventAudience::Channel { .. })
        {
            return Ok(None);
        }

        // An existing target can carry tighter current policy than an earlier
        // workspace grant. A delete keeps the producer's governing scope because
        // its target row may no longer be present.
        if let Some(
            route @ (EventRoute::Task { .. }
            | EventRoute::Approval { .. }
            | EventRoute::Run { .. }
            | EventRoute::ChangeSet { .. }),
        ) = &self.route
            && !self.removes_target()
            && !auth.topic(&route.topic()).await?
        {
            return Ok(None);
        }

        let mut event = self.event.clone();
        if let Some(run_id) = &event.run_id
            && !auth
                .topic(&Topic::RunUpdated {
                    run_id: run_id.clone(),
                })
                .await?
        {
            event.run_id = None;
        }
        Ok(Some(event))
    }
}

/// Replay one bounded committed scan through a fixed subscribe fence. Filtered
/// rows advance the scan without emitting a tombstone or per-event error.
pub async fn replay(
    scope: &WorkspaceScope,
    auth: &dyn StreamAuthorization,
    topic: &Topic,
    after: Cursor,
    through: Cursor,
    limit: usize,
) -> Result<EventPage, ReplayError> {
    if !topic.is_durable() || !(1..=100).contains(&limit) {
        return Err(ReplayError::InvalidCursor);
    }
    auth.revalidate().await?;
    if !auth.topic(topic).await? {
        return Err(ReplayError::Forbidden);
    }

    // Reading the metadata and the bounded rows in one MVCC snapshot prevents
    // concurrent pruning from making a missing range look like a terminal page.
    let batch = event_store::scan(scope, after, through.position())
        .await
        .map_err(|_| ReplayError::Unavailable)?;
    validate(scope, batch.state, after).await?;
    validate(scope, batch.state, through).await?;
    if after.position() > through.position() {
        return Err(ReplayError::InvalidCursor);
    }

    const MAX_PAGE_BYTES: usize = 1024 * 1024;
    let mut bytes = 1024;
    let mut data = Vec::new();
    let mut scanned = after.position();
    for row in batch.rows {
        if let Some(event) = row.event
            && event.matches(topic)
            && let Some(event) = event.project(auth).await?
        {
            let item = EventEntry {
                cursor: Cursor::new(through.namespace(), row.position),
                event,
            };
            let size = serde_json::to_vec(&item)
                .map_err(|_| ReplayError::Unavailable)?
                .len()
                + 1;
            if bytes + size > MAX_PAGE_BYTES || data.len() == limit {
                return Ok(page(data, scanned, through));
            }
            bytes += size;
            data.push(item);
        }
        scanned = row.position;
    }
    auth.revalidate().await?;
    let scanned = if batch.complete {
        through.position()
    } else {
        scanned
    };
    Ok(page(data, scanned, through))
}

/// The next cursor is the last scanned position, even for an empty page.
fn page(data: Vec<EventEntry>, scanned: u64, through: Cursor) -> EventPage {
    let next = (scanned < through.position()).then(|| Cursor::new(through.namespace(), scanned));
    EventPage {
        data,
        meta: EventPageMeta {
            next_cursor: NextCursor(next),
            prev_cursor: (),
            has_more: next.is_some(),
            through,
        },
    }
}
