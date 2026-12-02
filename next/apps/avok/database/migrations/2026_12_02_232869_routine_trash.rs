//! Adopt governed routine trash and index active schedule slots.

use laravel::db::AnyTransaction;

/// Preserve definitions and run history while hiding trashed schedules.
/// Installations upgraded from PHP may already have the trash column.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.routines ADD COLUMN IF NOT EXISTS deleted_at timestamp(0);
         CREATE INDEX IF NOT EXISTS routines_due_slots ON public.routines (workspace_id, next_run_at)
             WHERE is_active AND deleted_at IS NULL;",
    )
    .unprepared()
    .await?;
    Ok(())
}
