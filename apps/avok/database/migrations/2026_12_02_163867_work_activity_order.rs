//! Support newest-first Work activity scans of the workspace event log.

use laravel::db::Transaction;

/// Match the occurrence-time keyset order, including events with equal times.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE INDEX workspace_events_activity_order_idx
         ON public.workspace_events (workspace_id, occurred_at DESC, id DESC)
         WHERE audience IS NOT NULL",
    )
    .unprepared()
    .await?;
    Ok(())
}
