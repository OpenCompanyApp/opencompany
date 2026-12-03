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

/// Shared PHP-era receipt, scoped through its agent and matched against its
/// recorded workspace. New results include a digest of the normalized request.
#[model(table = "vfs_idempotency_keys")]
struct ReplayKey {
    id: Uuid,
    workspace_id: String,
    agent_id: String,
    idempotency_key: String,
    operation: String,
    path: String,
    result: Option<serde_json::Value>,
    expires_at: laravel::time::Timestamp,
}

impl ScopedModel for ReplayKey {
    type Owner = Through<crate::models::agents::Agent>;
}

impl OwnedThrough<crate::models::agents::Agent> for ReplayKey {
    const PARENT_KEY: Column<Self, String> = Self::agent_id;
}

/// Return a prior committed receipt, or remove an expired key before a new
/// mutation. The caller holds the workspace mutation lock through publication.
pub(crate) async fn replay(
    scope: &WorkspaceScope,
    agent: &str,
    key: &str,
) -> laravel::Result<Option<serde_json::Value>> {
    let workspace = scope.id().to_string();
    let row = scope
        .query::<ReplayKey>()
        .filter(ReplayKey::agent_id.eq(agent))
        .filter(ReplayKey::workspace_id.eq(workspace))
        .filter(ReplayKey::idempotency_key.eq(key))
        .first()
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    if row.expires_at <= laravel::time::Timestamp::now() {
        WorkspaceScope::delete::<ReplayKey>(scope, row.id).await?;
        return Ok(None);
    }
    Ok(Some(row.result.unwrap_or(serde_json::Value::Null)))
}

/// Insert inside the mutation transaction. Errors roll back the mutation and
/// its event so a retry never observes a partially committed receipt.
pub(crate) async fn remember(
    scope: &WorkspaceScope,
    agent: &str,
    key: &str,
    operation: &str,
    path: &str,
    result: serde_json::Value,
) -> laravel::Result<()> {
    let expires =
        laravel::time::Timestamp::now().checked_add(std::time::Duration::from_secs(86_400))?;
    WorkspaceScope::create::<ReplayKey>(
        scope,
        Uuid::new_v4(),
        agent.to_owned(),
        ScopedChanges::default()
            .set(ReplayKey::workspace_id, scope.id().to_string())?
            .set(ReplayKey::idempotency_key, key)?
            .set(ReplayKey::operation, operation)?
            .set(ReplayKey::path, path)?
            .set(ReplayKey::result, Some(result))?
            .set(ReplayKey::expires_at, expires)?,
    )
    .await?
    .ok_or_else(|| laravel::abort(404))?;
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/support/vfs_scope.rs"]
mod tests;

/// Replace a matching pending retry receipt inside approved publication. An
/// expired or reused key cannot overwrite a newer invocation's receipt.
pub(crate) async fn finish_replay(
    scope: &WorkspaceScope,
    agent: &str,
    key: &str,
    signature: &str,
    approval: &str,
    output: serde_json::Value,
) -> laravel::Result<()> {
    let Some(row) = scope
        .query::<ReplayKey>()
        .filter(ReplayKey::agent_id.eq(agent))
        .filter(ReplayKey::workspace_id.eq(scope.id().to_string()))
        .filter(ReplayKey::idempotency_key.eq(key))
        .first()
        .await?
    else {
        return Ok(());
    };
    let Some(mut receipt) = row.result else {
        return Ok(());
    };
    if receipt["signature"] == signature && receipt["output"]["approval_id"] == approval {
        receipt["output"] = output;
        WorkspaceScope::update::<ReplayKey>(
            scope,
            row.id,
            ScopedChanges::default().set(ReplayKey::result, Some(receipt))?,
        )
        .await?;
    }
    Ok(())
}
