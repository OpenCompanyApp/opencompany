//! Human directory projections are scoped by membership, because a human
//! account can be shared by multiple workspaces.

use serde::Serialize;

use super::{directory_page::DirectoryCursor, global_tables, workspace_scope::WorkspaceScope};

/// The only account fields visible to a workspace teammate.
#[derive(Serialize, laravel::db::FromRow)]
pub(crate) struct Person {
    pub id: String,
    pub name: String,
    email: Option<String>,
    avatar_url: Option<String>,
    presence: String,
    last_seen_at: Option<String>,
    created_at: String,
}

/// Read a page of human members with an authorized workspace predicate.
pub(crate) async fn page(
    scope: &WorkspaceScope,
    cursor: Option<&DirectoryCursor>,
    limit: u32,
) -> laravel::Result<Vec<Person>> {
    global_tables::directory_people(scope, None, cursor, limit).await
}

/// Return only a human with a membership in the path workspace.
pub(crate) async fn person(scope: &WorkspaceScope, id: &str) -> laravel::Result<Option<Person>> {
    Ok(global_tables::directory_people(scope, Some(id), None, 1)
        .await?
        .into_iter()
        .next())
}

/// Update the human's shared account heartbeat through their scoped membership.
pub(crate) async fn heartbeat(
    scope: &WorkspaceScope,
    actor: &str,
    presence: &str,
) -> laravel::Result<Option<bool>> {
    global_tables::record_heartbeat(scope, actor, presence).await
}

/// Resolve the authenticated member's other tenant IDs for shared-presence fanout.
pub(crate) async fn presence_workspaces(
    scope: &WorkspaceScope,
    actor: &str,
) -> laravel::Result<Vec<laravel::str::Uuid>> {
    global_tables::presence_workspaces(scope, actor).await
}
