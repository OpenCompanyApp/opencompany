//! Governed agent access to Work tasks for virtual projections and their
//! transactional publisher. The runtime keeps ownership of run lifecycles.

use laravel::{str::Uuid, time::Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    domains::{
        chat::{ChatAccess, not_found},
        events::{Actor, ActorType, Causality, EventAudience, EventEnvelope, EventLog, EventRoute},
        workspace_view::WorkspaceView,
    },
    models::{
        runtime::{RunTask, ToolStep, response_steps},
        work::tasks as repository,
        workspace_scope::WorkspaceScope,
    },
};

use super::approvals::redact;

pub(crate) use repository::TaskSelection;

pub(crate) const STATES: [&str; 6] = [
    "active",
    "cancelled",
    "completed",
    "failed",
    "paused",
    "pending",
];

/// Live workspace and channel visibility shared by point, suffix and collection reads.
pub(crate) struct AgentTasks<'a> {
    scope: &'a WorkspaceScope,
    agent: &'a str,
    readable: Vec<String>,
}

impl<'a> AgentTasks<'a> {
    /// Recheck both the agent and its represented human before loading Work rows.
    pub(crate) async fn new(
        scope: &'a WorkspaceScope,
        agent: &'a str,
        represented: Option<&'a str>,
    ) -> laravel::Result<Self> {
        WorkspaceView::for_agent(scope, agent, represented).await?;
        let chat = ChatAccess::for_agent(scope, agent, represented).await?;
        let readable = chat
            .readable_channels(None, None)
            .await?
            .into_iter()
            .map(|channel| channel.id)
            .collect();
        Ok(Self {
            scope,
            agent,
            readable,
        })
    }

    pub(crate) async fn task(&self, id: Uuid) -> laravel::Result<Option<RunTask>> {
        repository::related_task(self.scope, &self.readable, id).await
    }

    pub(crate) async fn by_suffix(&self, suffix: &str) -> laravel::Result<Vec<RunTask>> {
        repository::tasks_by_suffix(self.scope, &self.readable, suffix).await
    }

    pub(crate) async fn recent(
        &self,
        selection: TaskSelection<'_>,
        assigned: Option<&str>,
        limit: usize,
    ) -> laravel::Result<Vec<RunTask>> {
        repository::recent_tasks(self.scope, &self.readable, selection, assigned, limit).await
    }

    pub(crate) async fn count(&self, selection: TaskSelection<'_>) -> laravel::Result<u64> {
        repository::count_tasks(self.scope, &self.readable, selection).await
    }

    /// Steps are scoped through their task. Callers pass a task from this access.
    pub(crate) async fn steps(&self, task: &RunTask) -> laravel::Result<Vec<ToolStep>> {
        response_steps(self.scope, task.id).await
    }

    /// Compare the first observation under the record lock, then emit the
    /// channel-scoped Work invalidation in the publication transaction.
    pub(crate) async fn publish(
        &self,
        change: TaskChange,
        events: EventLog,
        causality: Causality,
    ) -> laravel::Result<()> {
        let live = self
            .scope
            .lock::<RunTask>(change.before.id)
            .await?
            .filter(|row| {
                row.channel_id
                    .as_ref()
                    .is_none_or(|id| self.readable.contains(id))
            })
            .ok_or_else(not_found)?;
        if live.agent_id.as_deref() != Some(self.agent) {
            return Err(laravel::abort(403));
        }
        let before = change.before;
        if live.updated_at != before.updated_at
            || live.title != before.title
            || live.description != before.description
            || live.status != before.status
            || live.priority != before.priority
            || live.channel_id != before.channel_id
            || live.completed_at != before.completed_at
        {
            return Err(super::conflict(
                "The task changed while the VFS change was pending.",
            ));
        }
        let after = change.after;
        repository::save_agent_patch(self.scope, &after, change.status_changed).await?;
        let audience = match after.channel_id {
            Some(id) => EventAudience::Channel {
                channel_id: id.parse()?,
            },
            None => EventAudience::Workspace,
        };
        let mut event = EventEnvelope::new(
            "task.updated".parse()?,
            "work".parse()?,
            Actor {
                kind: ActorType::Agent,
                id: Some(self.agent.parse()?),
            },
            audience,
        );
        event.causality = causality;
        event.route = Some(EventRoute::Task {
            task_id: after.id.to_string().parse()?,
        });
        event.public_payload = Some(json!({
            "action": "updated",
            "task": {"id": after.id, "status": after.status, "title": redact(&after.title),
                "parent_task_id": after.parent_task_id},
        }));
        events.append_current(self.scope, event).await?;
        Ok(())
    }
}

/// Exact, workspace-scoped bases and drafts for one task in a frozen set.
#[derive(Deserialize, Serialize)]
pub(crate) struct TaskChange {
    pub before: RunTask,
    pub after: RunTask,
    pub status_changed: bool,
}

/// A status patch changes the task record and PHP's completion marker only.
pub(crate) fn patch_status(task: &mut RunTask, status: &str, now: Timestamp) {
    task.status = status.to_owned();
    task.completed_at = (status == "completed").then_some(now);
}
