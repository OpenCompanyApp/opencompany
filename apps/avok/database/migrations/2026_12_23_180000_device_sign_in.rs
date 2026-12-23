//! Let the person who approves a device sign-in choose its workspace.

use laravel::db::Transaction;

/// A client that is not signed in cannot name a workspace, so a new grant has none.
/// Approval sets the workspace and the person together, and a denied grant has neither.
/// The grant's ID becomes the ID of the token it is exchanged for. Grants live for ten
/// minutes and no route created them before, so older rows are dropped.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "DELETE FROM public.identity_device_grants;
         ALTER TABLE public.identity_device_grants
            ALTER COLUMN workspace_id DROP NOT NULL,
            ADD COLUMN id uuid NOT NULL,
            ADD COLUMN device_name varchar(100) NOT NULL,
            ADD CONSTRAINT identity_device_grants_answer CHECK (
                (workspace_id IS NULL) = (user_id IS NULL)
                AND (denied_at IS NULL OR user_id IS NULL)
            )",
    )
    .unprepared()
    .await?;
    Ok(())
}
