//! Give every table row a version that changes with each write.

use laravel::db::Transaction;

/// Existing rows start with a new random version. Their history keeps its old
/// tokens, and the next change links the new version to it.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.data_table_rows
            ADD COLUMN version uuid NOT NULL DEFAULT gen_random_uuid()",
    )
    .unprepared()
    .await?;
    Ok(())
}
