//! Work operations use runtime-owned records and the shared authorization and event log.

use laravel::{http::StatusCode, time::Timestamp};
use serde_json::{Value, json};

use crate::{
    domains::{
        chat::ChatAccess,
        events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog, EventRoute},
    },
    http::{
        api_v1::{ErrorCode, problem},
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{
        workspace_scope::WorkspaceScope,
        workspaces::{Participant, participant},
    },
};

pub(crate) mod activity;
pub(crate) mod approvals;
pub(crate) mod purge;
pub(crate) mod reports;
pub(crate) mod runs;
pub(crate) mod tasks;
pub(crate) mod trash;

/// The current caller and scoped conversation policy for Work records.
pub(crate) struct WorkAccess<'a> {
    pub(crate) workspace: &'a AuthorizedWorkspace,
    pub(crate) principal: &'a Principal,
    pub(crate) chat: ChatAccess<'a>,
}

impl<'a> WorkAccess<'a> {
    /// Bind the workspace policy snapshot to the authenticated caller.
    pub(crate) fn new(workspace: &'a AuthorizedWorkspace, principal: &'a Principal) -> Self {
        Self {
            workspace,
            principal,
            chat: ChatAccess::human(workspace, principal.id()),
        }
    }

    /// The tenant scope established by identity extraction.
    pub(crate) fn scope(&self) -> &WorkspaceScope {
        self.workspace.scope()
    }

    /// Check the governing channel, if there is one, before loading a projection.
    pub(crate) async fn require_visible(&self, channel: Option<&str>) -> laravel::Result<()> {
        if let Some(channel) = channel {
            self.chat.readable_channel(channel).await?;
        }
        Ok(())
    }

    /// Resolve authorized channel IDs before applying list and aggregate filters.
    pub(crate) async fn readable(&self) -> laravel::Result<Vec<String>> {
        Ok(self
            .chat
            .readable_channels(None, None)
            .await?
            .into_iter()
            .map(|row| row.id)
            .collect())
    }

    /// Persist only the public fields of a Work invalidation. The Work write
    /// and event log entry commit together.
    pub(crate) async fn append(
        &self,
        kind: &str,
        route: EventRoute,
        channel: Option<&str>,
        body: Value,
    ) -> laravel::Result<()> {
        append_for_human(
            self.workspace,
            self.principal.id(),
            kind,
            route,
            channel,
            body,
        )
        .await
    }
}

/// Emit the same Work projection for a human verified by another transport.
pub(crate) async fn append_for_human(
    workspace: &AuthorizedWorkspace,
    actor: &str,
    kind: &str,
    route: EventRoute,
    channel: Option<&str>,
    body: Value,
) -> laravel::Result<()> {
    let audience = match channel {
        Some(id) => EventAudience::Channel {
            channel_id: id.parse()?,
        },
        None => EventAudience::Workspace,
    };
    let mut event = EventEnvelope::new(
        kind.parse()?,
        "work".parse()?,
        Actor {
            kind: ActorType::Human,
            id: Some(actor.parse()?),
        },
        audience,
    );
    event.route = Some(route);
    event.public_payload = Some(body);
    laravel::resolve::<EventLog>()
        .await?
        .append_current(workspace.scope(), event)
        .await?;
    Ok(())
}

/// Map a rejected lifecycle or retry claim to the common response code.
pub(crate) fn conflict(message: &str) -> laravel::Error {
    problem(StatusCode::CONFLICT, ErrorCode::Conflict, message)
}

/// Work uses a subset of the shared workspace roster projection.
pub(crate) fn actor(person: &Participant) -> Value {
    json!({
        "id": person.id, "name": person.name, "type": person.kind, "avatar_url": person.avatar,
        "status": person.status, "agent_type": person.agent_type.as_deref().map(|kind| kind.replace('-', "_")),
    })
}

/// Resolve an embedded actor through workspace membership or agent ownership.
pub(crate) async fn resolve_actor(
    scope: &WorkspaceScope,
    id: Option<&str>,
) -> laravel::Result<Value> {
    match id {
        Some(id) => Ok(participant(scope, id)
            .await?
            .as_ref()
            .map(actor)
            .unwrap_or(Value::Null)),
        None => Ok(Value::Null),
    }
}

/// Render nullable timestamps in UTC as required by the Work schema.
pub(crate) fn timestamp(value: Option<Timestamp>) -> Option<String> {
    value.map(|time| time.to_string())
}

mod trace;

pub(crate) mod agent_tasks;
