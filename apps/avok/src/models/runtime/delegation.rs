//! Validate persisted delegation lineage before creating a scoped child task.

use std::collections::BTreeSet;

use laravel::str::Uuid;

use crate::models::workspace_scope::WorkspaceScope;

use super::runs::{AgentRun, RunTask, agent_exists};

/// Causality and principal values to copy into the child task and run.
pub struct Delegation {
    pub causality_id: Uuid,
    pub depth: i16,
    pub principal: Option<String>,
    pub parent_task_id: Uuid,
}

/// Validate the target and walk the persisted parent lineage. Imported tasks
/// may not have a causality stamp, so follow their parent keys as well. A
/// corrupt, missing or foreign ancestor fails closed.
pub async fn check_delegation(
    scope: &WorkspaceScope,
    run: &AgentRun,
    target: &str,
    max_depth: u16,
) -> laravel::Result<Delegation> {
    if scope.id() != run.workspace_id || !agent_exists(scope, target).await? {
        return Err(laravel::Error::msg("Delegation target is unavailable."));
    }
    let mut next = Some(run.task_id);
    let mut ancestors = BTreeSet::new();
    while let Some(task) = next {
        if ancestors.len() > usize::from(max_depth) || !ancestors.insert(task) {
            return Err(laravel::Error::msg(
                "Delegation lineage exceeds its allowed depth.",
            ));
        }
        let row = scope
            .find::<RunTask>(task)
            .await?
            .ok_or_else(|| laravel::Error::msg("Delegation lineage is unavailable."))?;
        if row.agent_id.as_deref() == Some(target) {
            return Err(laravel::Error::msg(
                "Delegation would revisit an ancestor agent.",
            ));
        }
        next = row.parent_task_id;
    }
    let depth = usize::try_from(run.causality_depth)
        .ok()
        .and_then(|depth| depth.checked_add(1))
        .map(|depth| depth.max(ancestors.len()))
        .filter(|depth| *depth <= usize::from(max_depth))
        .and_then(|depth| i16::try_from(depth).ok())
        .ok_or_else(|| laravel::Error::msg("Delegation lineage exceeds its allowed depth."))?;
    Ok(Delegation {
        causality_id: run.causality_id.unwrap_or(run.id),
        depth,
        principal: run.on_behalf_of_user_id.clone(),
        parent_task_id: run.task_id,
    })
}
