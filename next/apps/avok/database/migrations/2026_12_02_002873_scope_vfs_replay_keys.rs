//! Scope VFS replay receipts through their owning agent.

use laravel::db::AnyTransaction;

/// Enforce ownership for all new receipts without rewriting old expired rows.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.vfs_idempotency_keys
         ADD CONSTRAINT vfs_idempotency_keys_agent_fk
         FOREIGN KEY (agent_id) REFERENCES public.users(id) ON DELETE CASCADE NOT VALID",
    )
    .unprepared()
    .await?;
    Ok(())
}
