//! Add the table-definition trash lifecycle from the v1 contract.

use laravel::db::AnyTransaction;

/// Restore keeps the parent and all of its children under the same IDs.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.data_tables ADD COLUMN IF NOT EXISTS deleted_at timestamp(0);
         CREATE INDEX IF NOT EXISTS data_tables_workspace_id_deleted_at_id_index
         ON public.data_tables (workspace_id, deleted_at, id)",
    ).unprepared().await?;
    Ok(())
}
