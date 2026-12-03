//! Read a bounded projection from the existing event log. Never read the
//! producer's private payload or trust historical rows with no audience.

use laravel::{
    db::Condition,
    model::{Column, model},
    pagination::{CursorPaginator, Paginate},
    str::Uuid,
    time::Timestamp,
};
use serde_json::Value;

use crate::models::workspace_scope::{Direct, ScopedModel, WorkspaceOwned, WorkspaceScope};

/// Work timeline fields on the immutable workspace log.
#[model(table = "workspace_events")]
pub(crate) struct ActivityEvent {
    pub id: Uuid,
    pub workspace_id: Uuid,
    #[column("type")]
    pub kind: String,
    pub actor_id: Option<String>,
    pub occurred_at: Timestamp,
    pub audience: Option<Value>,
    pub route: Option<Value>,
    pub public_payload: Option<Value>,
}
impl ScopedModel for ActivityEvent {
    type Owner = Direct;
}
impl WorkspaceOwned for ActivityEvent {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Optional Work timeline filters after validation by the API adapter.
pub(crate) struct Filters<'a> {
    pub kind: Option<&'a str>,
    pub actor: Option<&'a str>,
    pub since: Option<Timestamp>,
    pub hidden_approvals: &'a [String],
}

/// Filter by the recorded audience, caller and requested timeline type before
/// cursor pagination. Only recognized producers with safe routing are mapped.
pub(crate) fn page(
    scope: &WorkspaceScope,
    reader: &str,
    readable: &[String],
    filters: Filters<'_>,
    limit: u64,
) -> Paginate<CursorPaginator<ActivityEvent>> {
    use ActivityEvent as E;
    let Filters {
        kind,
        actor,
        since,
        hidden_approvals,
    } = filters;
    let audience = E::audience.path("type");
    let mut permission = audience.clone().eq("workspace")
        | (audience.clone().eq("recipient") & E::audience.path("user_id").eq(reader));
    if !readable.is_empty() {
        permission |=
            audience.eq("channel") & E::audience.path("channel_id").is_in(readable.to_vec());
    }
    let task = |action| E::kind.eq("task.updated") & E::public_payload.path("action").eq(action);
    if !hidden_approvals.is_empty() {
        let approval = E::route.path("approval_id");
        permission &= approval.clone().is_null() | approval.is_not_in(hidden_approvals.to_vec());
    }
    let approval = |status| {
        E::kind.eq("approval.updated") & E::public_payload.path("approval->status").eq(status)
    };
    let matches: [(&str, Condition); 8] = [
        (
            "message",
            E::kind.eq("message.posted") & E::audience.path("type").eq("channel"),
        ),
        ("task_started", task("started") | E::kind.eq("run.started")),
        (
            "task_completed",
            task("completed") | E::kind.eq("run.completed"),
        ),
        ("task_failed", task("failed") | E::kind.eq("run.failed")),
        (
            "approval_needed",
            approval("pending") | E::kind.eq("approval.requested"),
        ),
        ("approval_granted", approval("approved")),
        ("approval_rejected", approval("rejected")),
        (
            "agent_spawned",
            E::kind.eq("agent.created") | E::kind.eq("agent.spawned"),
        ),
    ];
    let types = matches
        .into_iter()
        .filter(|(candidate, _)| kind.is_none_or(|kind| candidate == &kind))
        .map(|(_, predicate)| predicate)
        .reduce(|left, right| left | right);
    let mut query = scope
        .query::<E>()
        .filter(E::audience.is_not_null())
        .filter(permission);
    if let Some(types) = types {
        query = query.filter(types);
    }
    if let Some(actor) = actor {
        query = query.filter(E::actor_id.eq(actor));
    }
    if let Some(since) = since {
        query = query.filter(E::occurred_at.ge(since));
    }
    query
        .order_by(E::occurred_at.desc())
        .order_by(E::id.desc())
        .cursor_paginate(limit)
}
