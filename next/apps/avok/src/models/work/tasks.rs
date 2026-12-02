//! Work queries and human-authored writes on the runtime's task and step models.

use crate::models::{
    runtime::{AgentRun, RunTask, ToolStep},
    workspace_scope::{
        Direct, ScopedChanges, ScopedModel, ScopedQuery, WorkspaceOwned, WorkspaceScope,
    },
};
use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use serde_json::Value;

/// Scoped list reference for manual tasks. General list access belongs to Lists.
#[model(table = "list_items")]
pub(crate) struct TaskListReference {
    pub id: String,
    pub workspace_id: Uuid,
    pub title: String,
    pub channel_id: Option<String>,
    deleted_at: Option<Timestamp>,
}
impl ScopedModel for TaskListReference {
    type Owner = Direct;
}
impl WorkspaceOwned for TaskListReference {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Resolve a non-trashed list item through the active workspace.
pub(crate) async fn list_item(
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<TaskListReference>> {
    scope
        .query::<TaskListReference>()
        .filter(TaskListReference::id.eq(id))
        .filter(TaskListReference::deleted_at.is_null())
        .first()
        .await
}

/// Compose a task query with the current channel visibility.
pub(crate) fn tasks(scope: &WorkspaceScope, readable: &[String]) -> ScopedQuery<RunTask> {
    scope
        .query::<RunTask>()
        .filter(super::visible(RunTask::channel_id, readable))
}

/// Scope runs before applying Work filters or keyset order.
pub(crate) fn runs(scope: &WorkspaceScope, readable: &[String]) -> ScopedQuery<AgentRun> {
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
pub(crate) fn steps(scope: &WorkspaceScope, task: Uuid) -> ScopedQuery<ToolStep> {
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
            changes = changes.set(RunTask::kind, value)?;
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
        Uuid::new_v4(),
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
