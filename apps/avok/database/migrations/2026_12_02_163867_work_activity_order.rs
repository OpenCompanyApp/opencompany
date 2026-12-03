//! Support newest-first Work activity scans of the workspace event log.

use laravel::db::AnyTransaction;

/// Match the occurrence-time keyset order, including events with equal times.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE INDEX workspace_events_activity_order_idx
         ON public.workspace_events (workspace_id, occurred_at DESC, id DESC)
         WHERE audience IS NOT NULL",
    )
    .unprepared()
    .await?;
    Ok(())
}
