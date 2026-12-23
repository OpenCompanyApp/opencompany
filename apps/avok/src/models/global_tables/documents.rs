//! Document permissions read under one consistent lock.

use laravel::{db, str::Uuid};

use crate::models::workspace_scope::WorkspaceScope;

/// Hold a read lock across document-tree and permission queries.
pub(in crate::models) async fn inspect_document_snapshot<T>(
    scope: &WorkspaceScope,
    read: impl AsyncFnOnce() -> laravel::Result<T>,
) -> laravel::Result<T> {
    let id = scope.id();
    db::transaction(async move |tx| {
        db::query!(
            tx,
            "SELECT id FROM public.workspaces WHERE id = {id} FOR SHARE"
        )
        .scalar::<Uuid>()
        .await?
        .ok_or_else(|| laravel::abort(404))?;
        Box::pin(read()).await
    })
    .await
}

/// Resolve folder grants for an actor known to belong to the selected workspace,
/// with the workspace folder that agents may write to by default.
pub(in crate::models) async fn document_folder_grants(
    scope: &WorkspaceScope,
    actor: &str,
) -> laravel::Result<opencompany_authz::facts::Context> {
    let workspace = scope.id();
    let rows = db::query!(
        "SELECT p.scope_key, p.permission
        FROM public.agent_permissions p JOIN public.users u ON u.id = p.agent_id
        WHERE u.id = {actor} AND u.workspace_id = {workspace} AND u.type = 'agent'
          AND p.scope_type = 'folder'"
    )
    .select()
    .await?;
    let mut allowed_folders = Vec::new();
    let mut denied_folders = Vec::new();
    for row in rows {
        let key = row.try_get("scope_key")?;
        if row.try_get::<String>("permission")? == "allow" {
            allowed_folders.push(key);
        } else {
            denied_folders.push(key);
        }
    }
    let shared_folder = db::query!(
        "SELECT shared_document_folder_id FROM public.workspaces WHERE id = {workspace}"
    )
    .scalar::<Option<String>>()
    .await?
    .flatten();
    Ok(opencompany_authz::facts::Context::DocumentRuntime {
        allowed_folders,
        denied_folders,
        shared_folder,
    })
}
