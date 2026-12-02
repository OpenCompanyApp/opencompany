//! Add a non-null cursor key while preserving original task timestamps.

use laravel::db::AnyTransaction;

/// Match creation-time order for dated tasks. Routine history still excludes
/// undated imports, and other task readers retain their original timestamps.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.tasks
         ADD COLUMN routine_history_at timestamp(0)
         GENERATED ALWAYS AS (COALESCE(created_at, TIMESTAMP '1970-01-01 00:00:00')) STORED NOT NULL",
    )
    .unprepared()
    .await?;
    Ok(())
}
