//! Compose approval queries using the same scoped rows as the runtime.

use serde_json::Value;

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

/// Agent approval views are additionally pinned to the original requester.
fn requested_by(
    scope: &WorkspaceScope,
    readable: &[String],
    agent: &str,
    pending: bool,
) -> ScopedQuery<RuntimeApproval> {
    let query = visible_approvals(scope, readable).filter(RuntimeApproval::requester_id.eq(agent));
    if pending {
        query.filter(RuntimeApproval::status.eq("pending"))
    } else {
        query
    }
}

pub(crate) async fn find_requested(
    scope: &WorkspaceScope,
    readable: &[String],
    agent: &str,
    pending: bool,
    id: &str,
) -> laravel::Result<Option<RuntimeApproval>> {
    requested_by(scope, readable, agent, pending)
        .filter(RuntimeApproval::id.eq(id))
        .first()
        .await
}

pub(crate) async fn page_requested(
    scope: &WorkspaceScope,
    readable: &[String],
    agent: &str,
    pending: bool,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<RuntimeApproval>> {
    requested_by(scope, readable, agent, pending)
        .filter(RuntimeApproval::created_at.is_not_null())
        .order_by(RuntimeApproval::created_at.expr().desc())
        .order_by(RuntimeApproval::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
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
    row: RuntimeApproval,
    responder: &str,
    status: &str,
    decision_scope: Option<&str>,
) -> laravel::Result<RuntimeApproval> {
    let now = Timestamp::now();
    let mut changes = ScopedChanges::default()
        .set(RuntimeApproval::status, status)?
        .set(RuntimeApproval::responded_by_id, Some(responder.to_owned()))?
        .set(RuntimeApproval::responded_at, now)?
        .set(RuntimeApproval::updated_at, now)?;
    if let Some(decision_scope) = decision_scope {
        let mut context = row
            .tool_execution_context
            .ok_or_else(|| laravel::Error::msg("Missing approval binding."))?;
        context["decision_scope"] = Value::String(decision_scope.into());
        changes = changes.set(RuntimeApproval::tool_execution_context, context)?;
    }
    WorkspaceScope::update::<RuntimeApproval>(scope, row.id.clone(), changes).await?;
    scope
        .find::<RuntimeApproval>(row.id)
        .await?
        .ok_or_else(|| laravel::Error::msg("Approval could not be resolved."))
}

/// Insert the exact governed purge choice. The caller also sets the root's
/// pointer to this card while still holding the workspace transition lock.
pub(crate) async fn insert_purge(
    scope: &WorkspaceScope,
    actor: &str,
    name: &str,
    context: Value,
) -> laravel::Result<RuntimeApproval> {
    use laravel::time::ToSpan;
    let now = Timestamp::now();
    let name: String = name.chars().take(220).collect();
    WorkspaceScope::create::<RuntimeApproval>(
        scope,
        laravel::str::Uuid::new_v4().to_string(),
        (),
        ScopedChanges::default()
            .set(RuntimeApproval::kind, "purge")?
            .set(RuntimeApproval::title, format!("Permanently remove {name}"))?
            .set(
                RuntimeApproval::description,
                "This workspace requires approval to permanently remove trash.",
            )?
            .set(RuntimeApproval::requester_id, actor)?
            .set(RuntimeApproval::tool_execution_context, context)?
            .set(RuntimeApproval::expires_at, now.checked_add(24.hours())?)?
            .set(RuntimeApproval::created_at, now)?
            .set(RuntimeApproval::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Purge approval could not be created."))
}

/// Retire an overdue pending card while its decision row is locked.
pub(crate) async fn expire(
    scope: &WorkspaceScope,
    row: &mut RuntimeApproval,
) -> laravel::Result<()> {
    WorkspaceScope::update::<RuntimeApproval>(
        scope,
        row.id.clone(),
        ScopedChanges::default()
            .set(RuntimeApproval::status, "expired")?
            .set(RuntimeApproval::updated_at, Timestamp::now())?,
    )
    .await?;
    row.status = "expired".into();
    Ok(())
}

/// Store completion only after a successful transactional purge.
pub(crate) async fn complete_purge(
    scope: &WorkspaceScope,
    row: &mut RuntimeApproval,
) -> laravel::Result<()> {
    let now = Timestamp::now();
    WorkspaceScope::update::<RuntimeApproval>(
        scope,
        row.id.clone(),
        ScopedChanges::default().set(RuntimeApproval::purge_completed_at, now)?,
    )
    .await?;
    row.purge_completed_at = Some(now);
    Ok(())
}

/// Persist replay evidence together with the local tool write. This requires
/// the workspace lock acquired when claiming the approval.
pub(crate) async fn record_imported_outcome(
    scope: &WorkspaceScope,
    row: &mut RuntimeApproval,
    context: Value,
) -> laravel::Result<()> {
    WorkspaceScope::update::<RuntimeApproval>(
        scope,
        row.id.clone(),
        ScopedChanges::default().set(RuntimeApproval::tool_execution_context, context.clone())?,
    )
    .await?;
    row.tool_execution_context = Some(context);
    Ok(())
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

/// Treat overdue pending cards as expired even before a maintenance run.
fn effective_status(status: &str) -> laravel::db::Condition {
    let overdue = RuntimeApproval::expires_at.le(Timestamp::now());
    match status {
        "pending" => {
            RuntimeApproval::status.eq("pending")
                & (RuntimeApproval::expires_at.is_null()
                    | RuntimeApproval::expires_at.gt(Timestamp::now()))
        }
        "expired" => {
            RuntimeApproval::status.eq("expired")
                | (RuntimeApproval::status.eq("pending") & overdue)
        }
        other => RuntimeApproval::status.eq(other.to_owned()),
    }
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
        list = list.filter(effective_status(status));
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
        expired: visible()
            .filter(effective_status("expired"))
            .count()
            .await?,
        rejected: visible()
            .filter(RuntimeApproval::status.eq("rejected"))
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
        .filter(effective_status("pending"))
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
