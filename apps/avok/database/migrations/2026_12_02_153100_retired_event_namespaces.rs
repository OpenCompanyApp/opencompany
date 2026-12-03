//! Preserve retired workspace namespaces so replay distinguishes a rebuild
//! from a cursor presented against a different workspace.

use laravel::db::AnyTransaction;

/// Install the workspace-scoped generation history used by resume validation.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE public.workspace_event_retired_namespaces (
            namespace uuid PRIMARY KEY,
            workspace_id uuid NOT NULL REFERENCES public.workspaces(id) ON DELETE CASCADE
         )",
    )
    .unprepared()
    .await?;
    Ok(())
}
