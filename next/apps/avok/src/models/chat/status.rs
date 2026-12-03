//! Scoped counters for chat status. Runtime owns its task and approval records.

use laravel::time::Timestamp;

use crate::models::{
    runtime::{RunTask, RuntimeApproval},
    workspace_scope::WorkspaceScope,
};

use super::Message;

/// The workspace health counters visible to the requesting chat reader.
pub struct StatusCounts {
    pub tasks_active: u64,
    pub tasks_completed: u64,
    pub tasks_today: u64,
    pub tasks_failed: u64,
    pub pending_approvals: u64,
    pub messages_total: u64,
    pub messages_today: u64,
}

/// Count only tasks, approvals and messages visible through the supplied
/// channel boundary. Channel-less tasks remain workspace-visible.
pub async fn status_counts(
    scope: &WorkspaceScope,
    readable: &[String],
    today: Timestamp,
) -> laravel::Result<StatusCounts> {
    let ids = readable.to_vec();
    let tasks = || {
        scope
            .query::<RunTask>()
            .filter(RunTask::channel_id.is_null() | RunTask::channel_id.is_in(ids.clone()))
    };
    let messages = || {
        scope
            .query::<Message>()
            .filter(Message::channel_id.is_in(ids.clone()))
            .filter(Message::deleted_at.is_null())
    };
    Ok(StatusCounts {
        tasks_active: tasks().filter(RunTask::status.eq("active")).count().await?,
        tasks_completed: tasks()
            .filter(RunTask::status.eq("completed"))
            .count()
            .await?,
        tasks_today: tasks()
            .filter(RunTask::status.eq("completed") & RunTask::updated_at.ge(today))
            .count()
            .await?,
        tasks_failed: tasks().filter(RunTask::status.eq("failed")).count().await?,
        pending_approvals: scope
            .query::<RuntimeApproval>()
            .filter(RuntimeApproval::channel_id.is_in(ids.clone()))
            .filter(crate::models::work::approvals::open_status())
            .count()
            .await?,
        messages_total: messages().count().await?,
        messages_today: messages()
            .filter(Message::created_at.ge(today))
            .count()
            .await?,
    })
}

/// The latest active task title for the roster. A task in an inaccessible
/// channel cannot appear as the agent's current task.
pub async fn current_task_title(
    scope: &WorkspaceScope,
    readable: &[String],
    agent: &str,
) -> laravel::Result<Option<String>> {
    Ok(scope
        .query::<RunTask>()
        .filter(RunTask::channel_id.is_null() | RunTask::channel_id.is_in(readable.to_vec()))
        .filter(RunTask::agent_id.eq(agent) & RunTask::status.eq("active"))
        .order_by(RunTask::started_at.desc())
        .order_by(RunTask::id.desc())
        .first()
        .await?
        .map(|task| task.title))
}

/// The latest chat response in the readable channel, for a specific agent
/// when the channel has identified its active participant.
pub async fn latest_response_task(
    scope: &WorkspaceScope,
    channel: &str,
    agent: Option<&str>,
) -> laravel::Result<Option<RunTask>> {
    let mut tasks = scope
        .query::<RunTask>()
        .filter(RunTask::channel_id.eq(channel) & RunTask::source.eq("chat"));
    if let Some(agent) = agent {
        tasks = tasks.filter(RunTask::agent_id.eq(agent));
    }
    tasks
        .order_by(RunTask::updated_at.desc())
        .order_by(RunTask::id.desc())
        .first()
        .await
}

/// Count the channel's live history after chat authorization.
pub async fn message_count(scope: &WorkspaceScope, channel: &str) -> laravel::Result<u64> {
    scope
        .query::<Message>()
        .filter(Message::channel_id.eq(channel) & Message::deleted_at.is_null())
        .count()
        .await
}
