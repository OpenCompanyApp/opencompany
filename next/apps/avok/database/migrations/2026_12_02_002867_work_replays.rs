//! Store the resource response in the same commit as a retryable Work mutation.

use laravel::db::AnyTransaction;

/// Install the Avok-owned receipt table. PHP's independently deployed receipt
/// schema remains outside this migration.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE public.avok_work_replays (
            id text PRIMARY KEY,
            workspace_id uuid NOT NULL REFERENCES public.workspaces(id) ON DELETE CASCADE,
            fingerprint text NOT NULL,
            body jsonb NOT NULL,
            expires_at timestamp NOT NULL
         )",
    )
    .unprepared()
    .await?;
    Ok(())
}
