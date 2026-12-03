//! Work queries and human-authored writes on the runtime's task and step models.

use crate::models::{
    runtime::{AgentRun, RunTask, ToolStep},
    workspace_scope::{ScopedChanges, ScopedQuery, WorkspaceScope},
};
use laravel::{pagination::CursorPaginator, str::Uuid, time::Timestamp};
use serde_json::Value;

/// Resolve a non-trashed list item through the shared Lists repository.
pub(crate) async fn list_item(
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<crate::models::lists::ListItem>> {
    match crate::models::lists::repository::item(scope, id, Some(false)).await {
        Ok(item) => Ok(Some(item)),
        Err(error) if error.status() == laravel::http::StatusCode::NOT_FOUND => Ok(None),
        Err(error) => Err(error),
    }
}

/// Compose a task query with the current channel visibility.
fn tasks(scope: &WorkspaceScope, readable: &[String]) -> ScopedQuery<RunTask> {
    scope
        .query::<RunTask>()
        .filter(super::visible(RunTask::channel_id, readable))
}

/// Scope runs before applying Work filters or keyset order.
fn runs(scope: &WorkspaceScope, readable: &[String]) -> ScopedQuery<AgentRun> {
    scope
        .query::<AgentRun>()
        .filter(super::visible(AgentRun::channel_id, readable))
}

/// Load the single logical run by task under the tenant predicate.
pub(crate) async fn task_run(
    scope: &WorkspaceScope,
    task: Uuid,
) -> laravel::Result<Option<AgentRun>> {
    scope
        .query::<AgentRun>()
        .filter(AgentRun::task_id.eq(task))
        .first()
        .await
}

/// Read steps through their parent task and preserve actual execution order.
fn steps(scope: &WorkspaceScope, task: Uuid) -> ScopedQuery<ToolStep> {
    scope.query::<ToolStep>().filter(ToolStep::task_id.eq(task))
}

/// Resolve the requested step only under the task in the URL.
pub(crate) async fn step(
    scope: &WorkspaceScope,
    task: Uuid,
    id: Uuid,
) -> laravel::Result<Option<ToolStep>> {
    steps(scope, task).filter(ToolStep::id.eq(id)).first().await
}

/// Editable metadata, where an optional outer value preserves explicit clears.
#[derive(Default)]
pub(crate) struct TaskDraft {
    pub title: Option<String>,
    pub description: Option<Option<String>>,
    pub kind: Option<String>,
    pub priority: Option<String>,
    pub agent: Option<Option<String>>,
    pub channel: Option<Option<String>>,
    pub due: Option<Option<Timestamp>>,
    pub parent: Option<Uuid>,
    pub item: Option<String>,
}

impl TaskDraft {
    fn changes(&self) -> laravel::Result<ScopedChanges<RunTask>> {
        let mut changes = ScopedChanges::default().set(RunTask::updated_at, Timestamp::now())?;
        if let Some(value) = self.title.clone() {
            changes = changes.set(RunTask::title, value)?;
        }
        if let Some(value) = self.description.clone() {
            changes = changes.set(RunTask::description, value)?;
        }
        if let Some(value) = self.kind.clone() {
            changes = changes.set(RunTask::r#type, value)?;
        }
        if let Some(value) = self.priority.clone() {
            changes = changes.set(RunTask::priority, value)?;
        }
        if let Some(value) = self.agent.clone() {
            changes = changes.set(RunTask::agent_id, value)?;
        }
        if let Some(value) = self.channel.clone() {
            changes = changes.set(RunTask::channel_id, value)?;
        }
        if let Some(value) = self.due {
            changes = changes.set(RunTask::due_at, value)?;
        }
        Ok(changes)
    }
}

/// Persist server-owned source and requester with the validated metadata.
pub(crate) async fn create_task(
    scope: &WorkspaceScope,
    actor: &str,
    draft: &TaskDraft,
) -> laravel::Result<RunTask> {
    WorkspaceScope::create::<RunTask>(
        scope,
        Uuid::new_v4(),
        (),
        draft
            .changes()?
            .set(RunTask::requester_id, actor)?
            .set(RunTask::source, "manual")?
            .set(RunTask::parent_task_id, draft.parent)?
            .set(RunTask::list_item_id, draft.item.clone())?
            .set(RunTask::created_at, Timestamp::now())?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Work task could not be created."))
}

/// Write only allowed metadata. The caller locks and validates runtime state.
pub(crate) async fn update_task(
    scope: &WorkspaceScope,
    task: Uuid,
    draft: &TaskDraft,
) -> laravel::Result<RunTask> {
    WorkspaceScope::update::<RunTask>(scope, task, draft.changes()?).await?;
    scope
        .find::<RunTask>(task)
        .await?
        .ok_or_else(crate::domains::chat::not_found)
}

/// Remove an authorized, already locked task after checking run state.
pub(crate) async fn delete_task(scope: &WorkspaceScope, task: Uuid) -> laravel::Result<()> {
    WorkspaceScope::delete::<RunTask>(scope, task).await?;
    Ok(())
}

/// Apply a validated transition to a task without a live worker.
pub(crate) async fn set_state(
    scope: &WorkspaceScope,
    task: &RunTask,
    status: &str,
    result: Option<Value>,
) -> laravel::Result<()> {
    let now = Timestamp::now();
    let mut changes = ScopedChanges::default()
        .set(RunTask::status, status)?
        .set(RunTask::updated_at, now)?;
    match status {
        "active" => {
            changes = changes
                .set(RunTask::started_at, task.started_at.unwrap_or(now))?
                .set(RunTask::completed_at, None::<Timestamp>)?
        }
        "completed" | "failed" => {
            changes = changes
                .set(RunTask::completed_at, now)?
                .set(RunTask::result, result)?
        }
        "cancelled" => changes = changes.set(RunTask::completed_at, now)?,
        _ => {}
    }
    WorkspaceScope::update::<RunTask>(scope, task.id, changes).await?;
    Ok(())
}

/// Append a manual Work step. Scope creation verifies the task foreign key.
pub(crate) async fn add_step(
    scope: &WorkspaceScope,
    task: Uuid,
    description: &str,
    kind: &str,
) -> laravel::Result<ToolStep> {
    let now = Timestamp::now();
    WorkspaceScope::create::<ToolStep>(
        scope,
        Uuid::now_v7(),
        task,
        ScopedChanges::default()
            .set(ToolStep::description, description)?
            .set(ToolStep::step_type, kind)?
            .set(ToolStep::metadata, serde_json::json!([]))?
            .set(ToolStep::created_at, now)?
            .set(ToolStep::updated_at, now)?,
    )
    .await?
    .ok_or_else(crate::domains::chat::not_found)
}

/// Edit descriptive metadata or complete a locked manual step.
pub(crate) async fn write_step(
    scope: &WorkspaceScope,
    step: &ToolStep,
    description: Option<&str>,
    kind: Option<&str>,
    complete: bool,
) -> laravel::Result<ToolStep> {
    let now = Timestamp::now();
    let mut changes = ScopedChanges::default().set(ToolStep::updated_at, now)?;
    if let Some(value) = description {
        changes = changes.set(ToolStep::description, value)?;
    }
    if let Some(value) = kind {
        changes = changes.set(ToolStep::step_type, value)?;
    }
    if complete {
        changes = changes
            .set(ToolStep::status, "completed")?
            .set(ToolStep::completed_at, now)?;
    }
    WorkspaceScope::update::<ToolStep>(scope, step.id, changes).await?;
    scope
        .find::<ToolStep>(step.id)
        .await?
        .ok_or_else(crate::domains::chat::not_found)
}

/// Read the task through the runtime model's workspace boundary.
pub(crate) async fn find_task(
    scope: &WorkspaceScope,
    id: Uuid,
) -> laravel::Result<Option<RunTask>> {
    scope.find::<RunTask>(id).await
}

/// Look up a fixture by its stable title in the fixture scope.
pub(crate) async fn find_title(
    scope: &WorkspaceScope,
    title: &str,
) -> laravel::Result<Option<RunTask>> {
    scope
        .query::<RunTask>()
        .filter(RunTask::title.eq(title))
        .first()
        .await
}

/// Validated filters for a workspace root task listing.
pub(crate) struct TaskFilters<'a> {
    pub status: Vec<&'a str>,
    pub agent_id: Option<&'a str>,
    pub requester_id: Option<&'a str>,
    pub channel_id: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub priority: Option<&'a str>,
    pub source: Option<&'a str>,
    pub search: Option<&'a str>,
}

/// Page root tasks newest first, applying all filters before cursoring.
pub(crate) async fn root_page(
    scope: &WorkspaceScope,
    readable: &[String],
    filters: TaskFilters<'_>,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<RunTask>> {
    let mut list = tasks(scope, readable).filter(RunTask::parent_task_id.is_null());
    if !filters.status.is_empty() {
        list = list.filter(RunTask::status.is_in(filters.status));
    }
    for condition in [
        filters.agent_id.map(|value| RunTask::agent_id.eq(value)),
        filters
            .requester_id
            .map(|value| RunTask::requester_id.eq(value)),
        filters
            .channel_id
            .map(|value| RunTask::channel_id.eq(value)),
        filters.kind.map(|value| RunTask::r#type.eq(value)),
        filters.priority.map(|value| RunTask::priority.eq(value)),
        filters.source.map(|value| RunTask::source.eq(value)),
        filters.search.map(|value| {
            let pattern = format!("%{value}%");
            RunTask::title.like(&pattern) | RunTask::description.like(&pattern)
        }),
    ]
    .into_iter()
    .flatten()
    {
        list = list.filter(condition);
    }
    list.filter(RunTask::created_at.is_not_null())
        .order_by(RunTask::created_at.expr().desc())
        .order_by(RunTask::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
}

/// Root task status totals for the current channel authorization set.
#[derive(serde::Serialize)]
pub(crate) struct TaskCounts {
    total: u64,
    pending: u64,
    active: u64,
    completed: u64,
}

/// Count only direct roots, matching the root-task list.
pub(crate) async fn root_counts(
    scope: &WorkspaceScope,
    readable: &[String],
) -> laravel::Result<TaskCounts> {
    let roots = || tasks(scope, readable).filter(RunTask::parent_task_id.is_null());
    Ok(TaskCounts {
        total: roots().count().await?,
        pending: roots()
            .filter(RunTask::status.eq("pending"))
            .count()
            .await?,
        active: roots().filter(RunTask::status.eq("active")).count().await?,
        completed: roots()
            .filter(RunTask::status.eq("completed"))
            .count()
            .await?,
    })
}

/// Direct children visible to the caller, ordered for both detail and lists.
fn children(scope: &WorkspaceScope, readable: &[String], parent: Uuid) -> ScopedQuery<RunTask> {
    tasks(scope, readable)
        .filter(RunTask::parent_task_id.eq(parent))
        .order_by(RunTask::created_at.expr().asc())
        .order_by(RunTask::id.asc())
}

/// Page the visible children of an already authorized task.
pub(crate) async fn child_page(
    scope: &WorkspaceScope,
    readable: &[String],
    parent: Uuid,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<RunTask>> {
    children(scope, readable, parent)
        .filter(RunTask::created_at.is_not_null())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
}

/// Load the visible children for task detail or lifecycle propagation.
pub(crate) async fn child_tasks(
    scope: &WorkspaceScope,
    readable: &[String],
    parent: Uuid,
) -> laravel::Result<Vec<RunTask>> {
    children(scope, readable, parent).get().await
}

/// Resolve a related task through the same list visibility rules.
pub(crate) async fn related_task(
    scope: &WorkspaceScope,
    readable: &[String],
    task: Uuid,
) -> laravel::Result<Option<RunTask>> {
    tasks(scope, readable)
        .filter(RunTask::id.eq(task))
        .first()
        .await
}

/// Resolve the run on a task detail page under the same channel boundary.
pub(crate) async fn related_run(
    scope: &WorkspaceScope,
    readable: &[String],
    task: Uuid,
) -> laravel::Result<Option<AgentRun>> {
    runs(scope, readable)
        .filter(AgentRun::task_id.eq(task))
        .first()
        .await
}

/// Count visible direct children, steps and completed steps for one summary.
pub(crate) async fn progress(
    scope: &WorkspaceScope,
    readable: &[String],
    task: Uuid,
) -> laravel::Result<(u64, u64, u64)> {
    let count = tasks(scope, readable)
        .filter(RunTask::parent_task_id.eq(task))
        .count()
        .await?;
    let total_steps = steps(scope, task).count().await?;
    let completed = steps(scope, task)
        .filter(ToolStep::status.eq("completed"))
        .count()
        .await?;
    Ok((count, total_steps, completed))
}

/// Page the runtime trace in execution order, starting at an opaque cursor.
pub(crate) async fn step_page(
    scope: &WorkspaceScope,
    task: Uuid,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<ToolStep>> {
    steps(scope, task)
        .filter(ToolStep::created_at.is_not_null())
        .order_by(ToolStep::created_at.expr().asc())
        .order_by(ToolStep::id.asc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
}

/// Page runs in channels the caller can read.
pub(crate) async fn run_page(
    scope: &WorkspaceScope,
    readable: &[String],
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<CursorPaginator<AgentRun>> {
    runs(scope, readable)
        .filter(AgentRun::created_at.is_not_null())
        .order_by(AgentRun::created_at.expr().desc())
        .order_by(AgentRun::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
}

/// Check the stable step fixture description without loading runtime metadata.
pub(crate) async fn fixture_step_exists(
    scope: &WorkspaceScope,
    task: Uuid,
    description: &str,
) -> laravel::Result<bool> {
    steps(scope, task)
        .filter(ToolStep::description.eq(description))
        .exists()
        .await
}

/// Shared task selections for the VFS projections, including subtasks.
#[derive(Clone, Copy, Default)]
pub(crate) enum TaskSelection<'a> {
    #[default]
    All,
    Open,
    Status(&'a str),
}

pub(crate) const TERMINAL_TASK_STATES: &[&str] = &["completed", "cancelled", "failed"];

impl TaskSelection<'_> {
    /// Apply identical membership tests to private drafts and database rows.
    pub(crate) fn matches(self, row: &RunTask) -> bool {
        match self {
            Self::All => true,
            Self::Open => !TERMINAL_TASK_STATES.contains(&row.status.as_str()),
            Self::Status(status) => row.status == status,
        }
    }

    fn query(self, scope: &WorkspaceScope, readable: &[String]) -> ScopedQuery<RunTask> {
        let query = tasks(scope, readable);
        match self {
            Self::All => query,
            Self::Open => query.filter(RunTask::status.is_not_in(TERMINAL_TASK_STATES.to_vec())),
            Self::Status(status) => query.filter(RunTask::status.eq(status)),
        }
    }
}

/// Keep task projections ordered by the last update, including imported rows.
pub(crate) async fn recent_tasks(
    scope: &WorkspaceScope,
    readable: &[String],
    selection: TaskSelection<'_>,
    assigned: Option<&str>,
    limit: usize,
) -> laravel::Result<Vec<RunTask>> {
    let mut query = selection.query(scope, readable);
    if let Some(agent) = assigned {
        query = query.filter(RunTask::agent_id.eq(agent));
    }
    query
        .order_by(RunTask::updated_at.desc())
        .order_by(RunTask::id.desc())
        .limit(limit as u64)
        .get()
        .await
}

/// Count a visible selection without fetching task titles or body content.
pub(crate) async fn count_tasks(
    scope: &WorkspaceScope,
    readable: &[String],
    selection: TaskSelection<'_>,
) -> laravel::Result<u64> {
    selection.query(scope, readable).count().await
}

/// A suffix is already validated as hex. Return at most two rows so the
/// caller can detect ambiguity without exposing records from other channels.
pub(crate) async fn tasks_by_suffix(
    scope: &WorkspaceScope,
    readable: &[String],
    suffix: &str,
) -> laravel::Result<Vec<RunTask>> {
    tasks(scope, readable)
        .filter(RunTask::id.expr().ends_with(suffix))
        .limit(2)
        .get()
        .await
}

/// Store only the fields belonging to the agent patch. As in PHP VFS, the
/// patch updates the Work record without dispatching or cancelling a run.
pub(crate) async fn save_agent_patch(
    scope: &WorkspaceScope,
    after: &RunTask,
    status_changed: bool,
) -> laravel::Result<()> {
    let mut changes = ScopedChanges::default()
        .set(RunTask::title, &after.title)?
        .set(RunTask::description, after.description.clone())?
        .set(RunTask::priority, &after.priority)?
        .set(RunTask::updated_at, after.updated_at)?;
    if status_changed {
        changes = changes
            .set(RunTask::status, &after.status)?
            .set(RunTask::completed_at, after.completed_at)?;
    }
    WorkspaceScope::update::<RunTask>(scope, after.id, changes).await?;
    Ok(())
}
