//! Session persistence under the run's workspace ownership and agent identity.
//! The repository accepts encrypted state only.

use laravel::{
    model::{Column, model},
    str::Uuid,
};

use crate::models::{
    runtime::AgentRun,
    workspace_scope::{OwnedThrough, ScopedChanges, ScopedModel, Through, WorkspaceScope},
};

/// A serialized shell environment scoped through its parent run.
#[model(table = "vfs_shell_sessions")]
struct ShellSession {
    #[key]
    run_id: Uuid,
    agent_id: String,
    ciphertext: String,
}

impl ScopedModel for ShellSession {
    type Owner = Through<AgentRun>;
}

impl OwnedThrough<AgentRun> for ShellSession {
    const PARENT_KEY: Column<Self, Uuid> = Self::run_id;
}

/// Return a session only for the current agent of a run in this workspace.
pub(crate) async fn session(
    scope: &WorkspaceScope,
    run: Uuid,
    agent: &str,
) -> laravel::Result<Option<String>> {
    Ok(scope
        .find::<ShellSession>(run)
        .await?
        .filter(|session| session.agent_id == agent)
        .map(|session| session.ciphertext))
}

/// Save under a locked run. The primary key is also the ownership FK, so the
/// scoped insert uses that key in both positions.
pub(crate) async fn save(
    scope: &WorkspaceScope,
    run: Uuid,
    agent: &str,
    ciphertext: String,
) -> laravel::Result<()> {
    WorkspaceScope::transaction(|| {
        Box::pin(async move {
            let owner = scope
                .lock::<AgentRun>(run)
                .await?
                .ok_or_else(|| laravel::abort(404))?;
            if owner.agent_id.as_deref() != Some(agent) {
                return Err(laravel::abort(404));
            }
            let values = ScopedChanges::default().set(ShellSession::ciphertext, ciphertext)?;
            if let Some(current) = scope.find::<ShellSession>(run).await? {
                if current.agent_id != agent {
                    return Err(laravel::abort(404));
                }
                WorkspaceScope::update(scope, run, values).await?;
            } else {
                WorkspaceScope::create(scope, run, run, values.set(ShellSession::agent_id, agent)?)
                    .await?
                    .ok_or_else(|| laravel::abort(404))?;
            }
            Ok(())
        })
    })
    .await
}
