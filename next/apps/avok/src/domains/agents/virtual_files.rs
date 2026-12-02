//! Runtime reads of agent identity and memory files. The same system document
//! layout supplies the settings API and prompt assembly.

use crate::{
    domains::{chat::not_found, workspace_view::WorkspaceView},
    models::{agents, docs::Document, workspace_scope::WorkspaceScope},
};

/// Read the fixed prompt and memory files only when the agent is the target,
/// its direct manager or report. A represented human must remain a workspace
/// participant, and the scoped repository conceals foreign target IDs.
pub(crate) async fn identity_files(
    scope: &WorkspaceScope,
    actor: &str,
    represented: Option<&str>,
    target: &str,
) -> laravel::Result<Vec<Document>> {
    let access = WorkspaceView::for_agent(scope, actor, represented).await?;
    let current = agents::find_agent(access.scope(), actor)
        .await?
        .ok_or_else(not_found)?;
    let target = agents::find_agent(access.scope(), target)
        .await?
        .ok_or_else(not_found)?;
    if current.id != target.id
        && current.manager_id.as_deref() != Some(&target.id)
        && target.manager_id.as_deref() != Some(&current.id)
    {
        return Err(laravel::abort(403));
    }
    agents::identity::files(access.scope(), &target).await
}
