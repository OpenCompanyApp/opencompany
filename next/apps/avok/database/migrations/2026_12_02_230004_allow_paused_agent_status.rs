//! Support the paused agent status already used by workspace command policy.

use laravel::db::AnyTransaction;

/// Both historical PHP databases and fresh Avok installs need the same check.
pub async fn migrate(transaction: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    transaction
        .query(
            "ALTER TABLE public.users DROP CONSTRAINT IF EXISTS users_status_check;
             ALTER TABLE public.users ADD CONSTRAINT users_status_check CHECK (
                 status IN ('idle', 'working', 'offline', 'sleeping', 'awaiting_approval', 'awaiting_delegation')
                 OR (type = 'agent' AND status = 'paused')
             );",
        )
        .unprepared()
        .await?;
    Ok(())
}
