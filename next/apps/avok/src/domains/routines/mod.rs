//! Workspace routine definitions and the cron-to-runtime handoff.

pub(crate) mod builtins;
mod definitions;
pub(crate) mod execution;
pub(crate) mod ruby;
pub(crate) mod schedule;

pub(crate) use definitions::{
    Change, TrashAction, editable, finish_purge, locked, mutate_trash, purge_expired, purge_root,
    save,
};
pub(crate) use execution::{dispatch, tick};

use laravel::{str::Uuid, validation::InvalidInput};
use sha2::{Digest, Sha256};

use crate::{
    domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog, EventRoute},
    models::{
        routines::{self, Routine},
        workspace_scope::WorkspaceScope,
    },
};

/// Hash exact source bytes or the normalized output and replay inputs.
pub(crate) fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) fn invalid(field: &str, message: impl Into<String>) -> laravel::Error {
    InvalidInput::new().with(field, message.into()).into()
}

/// Resolve a definition in the selected workspace and lifecycle state.
pub(crate) async fn definition(
    scope: &WorkspaceScope,
    id: &str,
    trashed: bool,
) -> laravel::Result<Routine> {
    routines::definition(scope, id, false)
        .await?
        .filter(|row| row.deleted_at.is_some() == trashed)
        .ok_or_else(|| laravel::abort(404))
}

/// Resolve all selections before applying any changes or preparing dispatches.
pub(crate) async fn selection(
    scope: &WorkspaceScope,
    ids: &[String],
) -> laravel::Result<Vec<Routine>> {
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        rows.push(definition(scope, id, false).await?);
    }
    Ok(rows)
}

/// Browse the live definitions behind an already authorized workspace view.
pub(crate) async fn inventory(
    view: &super::workspace_view::WorkspaceView,
    prefix: Option<&str>,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<laravel::pagination::CursorPaginator<Routine>> {
    routines::vfs_page(view.scope(), prefix, limit, cursor).await
}

async fn event(
    scope: &WorkspaceScope,
    kind: &str,
    actor: Option<&str>,
    routine: &str,
) -> laravel::Result<()> {
    let id = Uuid::new_v4();
    let mut event = EventEnvelope::new(
        kind.parse()?,
        "routines".parse()?,
        Actor {
            kind: if actor.is_some() {
                ActorType::Human
            } else {
                ActorType::System
            },
            id: actor.map(str::parse).transpose()?,
        },
        EventAudience::Workspace,
    );
    event.subject = Some(format!("/routines/{routine}"));
    event.route = Some(EventRoute::Object);
    event.idempotency_key = Some(format!("routine:definition:{id}"));
    let payload = serde_json::json!({"routine_id": routine});
    event.payload = Some(payload.clone());
    event.public_payload = Some(payload);
    laravel::resolve::<EventLog>()
        .await?
        .append_current(scope, event)
        .await?;
    Ok(())
}
