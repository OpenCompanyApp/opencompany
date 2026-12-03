//! Routine definitions, immutable script sources and workspace-scoped claims.

use laravel::{
    model::{Column, model},
    pagination::CursorPaginator,
    str::Uuid,
    time::Timestamp,
};
use serde_json::{Value, json};

use crate::{
    domains::events::Causality,
    models::{
        runtime::RunTask,
        workspace_scope::{Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope},
    },
};

/// The PHP-compatible definition. Trash keeps the previous enabled state.
#[model(table = "routines")]
pub struct Routine {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub kind: String,
    pub built_in_key: Option<String>,
    pub agent_id: Option<String>,
    pub instructions: Option<String>,
    pub script: Option<String>,
    pub script_runtime: Option<String>,
    pub script_digest: Option<String>,
    pub script_engine_digest: Option<String>,
    pub script_validated_at: Option<Timestamp>,
    pub version: i32,
    pub mode: String,
    pub notify: String,
    pub last_output_digest: Option<String>,
    pub cron_expression: String,
    pub timezone: String,
    pub is_active: bool,
    pub last_run_at: Option<Timestamp>,
    pub next_run_at: Option<Timestamp>,
    pub run_count: i32,
    pub consecutive_failures: i32,
    pub channel_id: Option<String>,
    pub keep_history: bool,
    pub created_by_id: Option<String>,
    pub last_result: Option<Value>,
    pub deleted_at: Option<Timestamp>,
    pub purge_approval_id: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for Routine {
    type Owner = Direct;
}
impl WorkspaceOwned for Routine {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Immutable source. Verify the scoped parent separately before lookup because
/// the legacy schema stores workspace and routine identifiers independently.
#[model(table = "routine_script_revisions")]
pub struct ScriptRevision {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub routine_id: String,
    pub runtime: Option<String>,
    pub source: String,
    pub source_digest: String,
    pub engine_digest: Option<String>,
    pub status: String,
    pub created_at: Timestamp,
}

impl ScopedModel for ScriptRevision {
    type Owner = Direct;
}
impl WorkspaceOwned for ScriptRevision {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Paginate active inventory by name or trash by its stable identifier.
pub async fn definitions(
    scope: &WorkspaceScope,
    trashed: bool,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<Routine>> {
    let query = scope.query::<Routine>();
    let query = if trashed {
        query.filter(Routine::deleted_at.is_not_null())
    } else {
        query
            .filter(Routine::deleted_at.is_null())
            .order_by(Routine::name.asc())
    };
    query
        .order_by(Routine::id.asc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
}

/// VFS inventory is ordered by creation, so a runtime update cannot move
/// a routine across a page boundary. An alias can narrow by an ID prefix.
pub(crate) async fn vfs_page(
    scope: &WorkspaceScope,
    prefix: Option<&str>,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<Routine>> {
    let mut query = scope
        .query::<Routine>()
        .filter(Routine::deleted_at.is_null());
    if let Some(prefix) = prefix {
        query = query.filter(Routine::id.like(format!("{prefix}%")));
    }
    query
        .filter(Routine::created_at.is_not_null())
        .order_by(Routine::created_at.expr().desc())
        .order_by(Routine::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
}

/// Return only plausible claims. The transaction must check each slot again.
pub async fn due(scope: &WorkspaceScope, now: Timestamp) -> laravel::Result<Vec<Routine>> {
    scope
        .query::<Routine>()
        .filter(
            Routine::deleted_at.is_null()
                & Routine::is_active.eq(true)
                & Routine::next_run_at.le(now),
        )
        .order_by(Routine::next_run_at.asc())
        .order_by(Routine::id.asc())
        .get()
        .await
}

/// A validated routine write. Nullable fields distinguish clearing a value
/// from leaving it alone. Scope owns IDs and workspace assignment.
#[derive(Default)]
pub(crate) struct RoutineWrite {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
    pub kind: Option<String>,
    pub agent_id: Option<String>,
    pub instructions: Option<String>,
    pub script: Option<String>,
    pub script_runtime: Option<Option<String>>,
    pub script_digest: Option<String>,
    pub script_engine_digest: Option<String>,
    pub script_validated_at: Option<Timestamp>,
    pub version: Option<i32>,
    pub mode: Option<String>,
    pub notify: Option<String>,
    pub last_output_digest: Option<String>,
    pub cron_expression: Option<String>,
    pub timezone: Option<String>,
    pub is_active: Option<bool>,
    pub last_run_at: Option<Timestamp>,
    pub next_run_at: Option<Option<Timestamp>>,
    pub run_count: Option<i32>,
    pub consecutive_failures: Option<i32>,
    pub channel_id: Option<Option<String>>,
    pub keep_history: Option<bool>,
    pub created_by_id: Option<String>,
    pub last_result: Option<Value>,
    pub deleted_at: Option<Option<Timestamp>>,
}

/// Attach one Work approval to the currently locked routine trash visit.
pub(crate) async fn attach_purge(
    scope: &WorkspaceScope,
    id: &str,
    approval: &str,
) -> laravel::Result<()> {
    WorkspaceScope::update::<Routine>(
        scope,
        id.to_owned(),
        ScopedChanges::default().set(Routine::purge_approval_id, Some(approval.to_owned()))?,
    )
    .await?;
    Ok(())
}

/// Bind all writes through the tenant scope. Callers hold the workspace fence
/// while constructing a patch from persisted state.
pub(crate) async fn save(
    scope: &WorkspaceScope,
    id: &str,
    write: RoutineWrite,
    creating: bool,
) -> laravel::Result<Routine> {
    let now = Timestamp::now();
    let mut changes = ScopedChanges::default().set(Routine::updated_at, now)?;
    if write.deleted_at.is_some() {
        changes = changes.set(Routine::purge_approval_id, None::<String>)?;
    }

    macro_rules! fields {
        ($($field:ident),+ $(,)?) => {
            $(if let Some(value) = write.$field {
                changes = changes.set(Routine::$field, value)?;
            })+
        };
    }
    fields!(
        name,
        description,
        kind,
        agent_id,
        instructions,
        script,
        script_runtime,
        script_digest,
        script_engine_digest,
        script_validated_at,
        version,
        mode,
        notify,
        last_output_digest,
        cron_expression,
        timezone,
        is_active,
        last_run_at,
        next_run_at,
        run_count,
        consecutive_failures,
        channel_id,
        keep_history,
        created_by_id,
        last_result,
        deleted_at,
    );
    if creating {
        return WorkspaceScope::create(
            scope,
            id.to_owned(),
            (),
            changes.set(Routine::created_at, now)?,
        )
        .await?
        .ok_or_else(|| laravel::Error::msg("Routine creation failed."));
    }
    WorkspaceScope::update(scope, id.to_owned(), changes).await?;
    scope
        .find(id.to_owned())
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Record a source once for each historical digest/runtime/engine identity.
pub async fn archive_source(scope: &WorkspaceScope, routine: &Routine) -> laravel::Result<()> {
    let Some(source) = routine.script.as_deref() else {
        return Ok(());
    };
    let digest = crate::domains::routines::digest(source.as_bytes());
    if scope
        .query::<ScriptRevision>()
        .filter(ScriptRevision::routine_id.eq(routine.id.as_str()))
        .filter(ScriptRevision::source_digest.eq(digest.as_str()))
        .filter(ScriptRevision::runtime.eq(routine.script_runtime.clone()))
        .filter(ScriptRevision::engine_digest.eq(routine.script_engine_digest.clone()))
        .exists()
        .await?
    {
        return Ok(());
    }
    WorkspaceScope::create::<ScriptRevision>(
        scope,
        Uuid::new_v4(),
        (),
        ScopedChanges::default()
            .set(ScriptRevision::routine_id, &routine.id)?
            .set(ScriptRevision::source, source)?
            .set(ScriptRevision::source_digest, digest)?
            .set(ScriptRevision::runtime, routine.script_runtime.clone())?
            .set(
                ScriptRevision::engine_digest,
                routine.script_engine_digest.clone(),
            )?
            .set(
                ScriptRevision::status,
                if routine.script_runtime.as_deref() == Some(crate::config::code::RUNTIME) {
                    "validated"
                } else {
                    "unadmitted"
                },
            )?
            .set(ScriptRevision::created_at, Timestamp::now())?,
    )
    .await?;
    Ok(())
}

/// Revision list projection. Even a full metadata page never loads source text.
#[model(table = "routine_script_revisions")]
pub struct RevisionSummary {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub routine_id: String,
    pub runtime: Option<String>,
    pub source_digest: String,
    pub engine_digest: Option<String>,
    pub status: String,
    pub created_at: Timestamp,
}

impl ScopedModel for RevisionSummary {
    type Owner = Direct;
}
impl WorkspaceOwned for RevisionSummary {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// List newest source revisions under the authorized routine.
pub async fn revisions(
    scope: &WorkspaceScope,
    id: &str,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<RevisionSummary>> {
    scope
        .query::<RevisionSummary>()
        .filter(RevisionSummary::routine_id.eq(id))
        .order_by(RevisionSummary::created_at.desc())
        .order_by(RevisionSummary::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
}

/// Remove source revisions and the definition atomically. Work owns the tasks.
pub async fn purge(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    for revision in scope
        .query::<ScriptRevision>()
        .filter(ScriptRevision::routine_id.eq(id))
        .get()
        .await?
    {
        WorkspaceScope::delete::<ScriptRevision>(scope, revision.id).await?;
    }
    WorkspaceScope::delete::<Routine>(scope, id.to_owned()).await?;
    Ok(())
}

/// Task projection for routine history. The cursor key is non-null in
/// PostgreSQL and equals the original timestamp for all selected rows.
#[model(table = "tasks")]
pub struct RoutineRun {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub title: String,
    pub status: String,
    pub source: Option<String>,
    pub agent_id: Option<String>,
    pub context: Option<Value>,
    pub result: Option<Value>,
    pub started_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub routine_history_at: Timestamp,
}

impl ScopedModel for RoutineRun {
    type Owner = Direct;
}

impl WorkspaceOwned for RoutineRun {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Preserve PHP history through the task context and use the same query for
/// new runs. The task belongs to Work and outlives routine purge.
pub async fn history(
    scope: &WorkspaceScope,
    id: &str,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<RoutineRun>> {
    scope
        .query::<RoutineRun>()
        .filter(RoutineRun::source.eq("routine"))
        .filter(RoutineRun::context.json_contains(json!({"routine_id": id})))
        .filter(RoutineRun::created_at.is_not_null())
        .order_by(RoutineRun::routine_history_at.desc())
        .order_by(RoutineRun::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
}

/// Commit one durable task from a locked definition. The owner is the only
/// principal passed to the runtime, irrespective of how the run was triggered.
pub async fn create_task(
    scope: &WorkspaceScope,
    routine: &Routine,
    owner: &str,
    channel: &str,
    number: i32,
    causality: Causality,
    context: Value,
) -> laravel::Result<Uuid> {
    let kind = if routine.kind == "script" {
        "Script"
    } else {
        "Routine"
    };
    let title: String = format!("{kind}: {}", routine.name)
        .chars()
        .take(255)
        .collect();
    let now = Timestamp::now();
    let depth = i16::try_from(causality.depth()).map_err(laravel::Error::from)?;
    let id = Uuid::new_v4();
    WorkspaceScope::create::<RunTask>(
        scope,
        id,
        (),
        ScopedChanges::default()
            .set(RunTask::title, title)?
            .set(RunTask::description, routine.instructions.clone())?
            .set(RunTask::source, "routine")?
            .set(RunTask::agent_id, routine.agent_id.clone())?
            .set(RunTask::requester_id, owner)?
            .set(RunTask::channel_id, channel)?
            .set(RunTask::context, context)?
            .set(RunTask::causality_id, causality.id())?
            .set(RunTask::causality_depth, depth)?
            .set(RunTask::created_at, now)?
            .set(RunTask::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Routine task creation failed."))?;
    WorkspaceScope::update(
        scope,
        routine.id.clone(),
        ScopedChanges::default().set(Routine::run_count, number)?,
    )
    .await?;
    Ok(id)
}

/// Resolve a scoped definition, optionally taking its update lock in the
/// current transaction.
pub async fn definition(
    scope: &WorkspaceScope,
    id: &str,
    lock: bool,
) -> laravel::Result<Option<Routine>> {
    if lock {
        scope.lock(id.to_owned()).await
    } else {
        scope.find(id.to_owned()).await
    }
}

/// Persist a script's outcome under the runtime's active lease transaction.
pub(crate) async fn save_result(
    scope: &WorkspaceScope,
    task: Uuid,
    result: Value,
) -> laravel::Result<()> {
    WorkspaceScope::update(
        scope,
        task,
        ScopedChanges::default().set(RunTask::result, result)?,
    )
    .await?;
    Ok(())
}

/// Fetch this identifier only under the caller's already scoped routine.
pub async fn revision(
    scope: &WorkspaceScope,
    routine: &str,
    id: Uuid,
) -> laravel::Result<Option<ScriptRevision>> {
    scope
        .query::<ScriptRevision>()
        .filter(ScriptRevision::routine_id.eq(routine))
        .filter(ScriptRevision::id.eq(id))
        .first()
        .await
}

/// Bound each maintenance pass to a batch per tenant.
pub(crate) async fn expired(
    scope: &WorkspaceScope,
    cutoff: Timestamp,
) -> laravel::Result<Vec<String>> {
    Ok(scope
        .query::<Routine>()
        .filter(Routine::deleted_at.le(cutoff))
        .filter(Routine::kind.ne("builtin"))
        .order_by(Routine::deleted_at.asc())
        .order_by(Routine::id.asc())
        .limit(100)
        .get()
        .await?
        .into_iter()
        .map(|row| row.id)
        .collect())
}
