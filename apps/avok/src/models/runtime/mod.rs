//! Workspace-scoped persistence for the agent runtime and its control evidence.

mod executions;
pub(crate) use executions::{existing_tool, live_task, release_parked_tool};

pub use executions::{Claim, ToolPosition, ToolStep, claim_tool, finish_tool, response_steps};
mod runs;
pub(crate) use runs::{
    dispatch_due, ensure_chat_task, finish_from_work, heartbeat_tool, overview_tasks,
    reserve_dispatch, task_for, task_prompt,
};

pub use runs::{
    Admission, AgentRun, ChatTrigger, Lease, RunKind, RunState, RunTask, admit, cancel,
    cancel_response_task, checkpoint, complete, ensure_run, fail, find_run, pause, reconcile,
    response_tasks, resume, resume_approval, settle,
};

/// Select the scopes that have persisted running work. Scheduled repair
/// decides lease expiry and writes through the same scoped transitions.
pub(crate) async fn running_scopes()
-> laravel::Result<Vec<crate::models::workspace_scope::WorkspaceScope>> {
    Ok(super::global_tables::running_workspaces()
        .await?
        .into_iter()
        .map(crate::models::workspace_scope::WorkspaceScope::new)
        .collect())
}

pub(crate) use super::integrations::settings::{
    integration_keys, provider_settings, seed_model_settings,
};

pub(crate) use super::agents::grants::tool_permission;

mod journal;
pub(crate) use journal::UsageRow;
pub use journal::{TurnUsage, save_journal};
pub(crate) use journal::{record_compaction_usage, record_gateway_usage};

mod compaction;
pub(crate) use compaction::{ConversationSummary, conversation_summary, save_summary};

mod delegation;
pub use delegation::{Delegation, check_delegation};

mod identity;
pub(crate) use identity::agent_brain;
pub use identity::{AgentIdentity, agent_identity};

mod events;

mod approvals;
pub use approvals::{CallPin, RuntimeApproval, approval_cards};
pub(crate) use approvals::{
    approval_for_position, change_set_receipts, complete_change_set, find_approval,
    request_approval,
};
