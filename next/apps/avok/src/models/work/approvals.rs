//! Compose approval queries using the same scoped rows as the runtime.

use crate::models::{
    runtime::RuntimeApproval,
    workspace_scope::{ScopedChanges, ScopedQuery, WorkspaceScope},
    workspaces::list_participants,
};
use laravel::{numeric::Decimal, pagination::CursorPaginator, str::Uuid, time::Timestamp};

/// Restrict lists and counters to the current channel authorization set.
fn visible_approvals(scope: &WorkspaceScope, readable: &[String]) -> ScopedQuery<RuntimeApproval> {
    scope
        .query::<RuntimeApproval>()
        .filter(super::visible(RuntimeApproval::channel_id, readable))
}

/// Match captions and workspace-visible requester names.
async fn search(
    scope: &WorkspaceScope,
    query: ScopedQuery<RuntimeApproval>,
    search: &str,
) -> laravel::Result<ScopedQuery<RuntimeApproval>> {
    let pattern = format!("%{search}%");
    let mut matched =
        RuntimeApproval::title.like(&pattern) | RuntimeApproval::description.like(&pattern);
    let search = search.to_lowercase();
    let requesters = list_participants(scope)
        .await?
        .into_iter()
        .filter(|person| person.name.to_lowercase().contains(&search))
        .map(|person| person.id)
        .collect::<Vec<_>>();
    if !requesters.is_empty() {
        matched |= RuntimeApproval::requester_id.is_in(requesters);
    }
    Ok(query.filter(matched))
}

/// Create a descriptive request. This path has no field for executable context.
pub(crate) async fn insert_approval(
    scope: &WorkspaceScope,
    kind: &str,
    title: &str,
    description: &str,
    requester: &str,
    channel: &str,
    amount: Option<Decimal>,
) -> laravel::Result<RuntimeApproval> {
    let now = Timestamp::now();
    WorkspaceScope::create::<RuntimeApproval>(
        scope,
        Uuid::new_v4().to_string(),
        (),
        ScopedChanges::default()
            .set(RuntimeApproval::kind, kind)?
            .set(RuntimeApproval::title, title)?
            .set(RuntimeApproval::description, description)?
            .set(RuntimeApproval::requester_id, requester)?
            .set(RuntimeApproval::channel_id, Some(channel.to_owned()))?
            .set(RuntimeApproval::amount, amount)?
            .set(RuntimeApproval::status, "pending")?
            .set(RuntimeApproval::created_at, now)?
            .set(RuntimeApproval::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Approval could not be created."))
}

/// Settle a row already locked and authorized by the Work resolver.
pub(crate) async fn claim(
    scope: &WorkspaceScope,
    id: &str,
    responder: &str,
    status: &str,
) -> laravel::Result<RuntimeApproval> {
    let now = Timestamp::now();
    WorkspaceScope::update::<RuntimeApproval>(
        scope,
        id.to_owned(),
        ScopedChanges::default()
            .set(RuntimeApproval::status, status)?
            .set(RuntimeApproval::responded_by_id, Some(responder.to_owned()))?
            .set(RuntimeApproval::responded_at, now)?
            .set(RuntimeApproval::updated_at, now)?,
    )
    .await?;
    scope
        .find::<RuntimeApproval>(id.to_owned())
        .await?
        .ok_or_else(|| laravel::Error::msg("Approval could not be resolved."))
}

/// Install the E2E-only legacy VFS scope preview used by the SPA tests.
pub(crate) async fn seed_preview(
    scope: &WorkspaceScope,
    agent: &str,
    title: &str,
) -> laravel::Result<()> {
    if scope
        .query::<RuntimeApproval>()
        .filter(RuntimeApproval::title.eq(title))
        .exists()
        .await?
    {
        return Ok(());
    }
    WorkspaceScope::create::<RuntimeApproval>(
        scope,
        Uuid::new_v4().to_string(),
        (),
        ScopedChanges::default()
            .set(RuntimeApproval::kind, "access")?
            .set(RuntimeApproval::title, title)?
            .set(RuntimeApproval::requester_id, agent)?
            .set(RuntimeApproval::description, "Read the onboarding notes.")?
            .set(
                RuntimeApproval::tool_execution_context,
                serde_json::json!({
                    "vfs_approval": {"subject":"onboarding/notes.md", "approval_tool":"read"}
                }),
            )?
            .set(RuntimeApproval::created_at, Timestamp::now())?
            .set(RuntimeApproval::updated_at, Timestamp::now())?,
    )
    .await?;
    Ok(())
}

/// Parsed approval list filters. No executable request fields can be searched.
pub(crate) struct ApprovalFilters<'a> {
    pub status: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub search: Option<&'a str>,
}

/// Page visible approvals newest first with a stable ID tie-breaker.
pub(crate) async fn page(
    scope: &WorkspaceScope,
    readable: &[String],
    filters: ApprovalFilters<'_>,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<RuntimeApproval>> {
    let mut list = visible_approvals(scope, readable);
    if let Some(status) = filters.status {
        list = list.filter(RuntimeApproval::status.eq(status));
    }
    if let Some(kind) = filters.kind {
        list = list.filter(RuntimeApproval::kind.eq(kind));
    }
    if let Some(term) = filters.search {
        list = search(scope, list, term).await?;
    }
    list.filter(RuntimeApproval::created_at.is_not_null())
        .order_by(RuntimeApproval::created_at.expr().desc())
        .order_by(RuntimeApproval::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
}

/// Total and status counters for the visible approval queue.
#[derive(serde::Serialize)]
pub(crate) struct ApprovalCounts {
    total: u64,
    pending: u64,
    approved: u64,
    rejected: u64,
    /// Purge approvals past their deadline (GIN-2863). Counted from the stored status, so it
    /// stays truthful once governed purge (GIN-2873) starts expiring requests.
    expired: u64,
}

/// Count approvals with the same workspace and channel predicate as the page.
pub(crate) async fn counts(
    scope: &WorkspaceScope,
    readable: &[String],
) -> laravel::Result<ApprovalCounts> {
    let visible = || visible_approvals(scope, readable);
    Ok(ApprovalCounts {
        total: visible().count().await?,
        pending: pending_count(scope, readable).await?,
        approved: visible()
            .filter(RuntimeApproval::status.eq("approved"))
            .count()
            .await?,
        rejected: visible()
            .filter(RuntimeApproval::status.eq("rejected"))
            .count()
            .await?,
        expired: visible()
            .filter(RuntimeApproval::status.eq("expired"))
            .count()
            .await?,
    })
}

/// Count pending requests for the workspace status report.
pub(crate) async fn pending_count(
    scope: &WorkspaceScope,
    readable: &[String],
) -> laravel::Result<u64> {
    visible_approvals(scope, readable)
        .filter(RuntimeApproval::status.eq("pending"))
        .count()
        .await
}

/// Lock the tenant's pending-target row before authorizing a decision.
pub(crate) async fn lock_approval(
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<RuntimeApproval>> {
    scope.lock::<RuntimeApproval>(id.to_owned()).await
}
