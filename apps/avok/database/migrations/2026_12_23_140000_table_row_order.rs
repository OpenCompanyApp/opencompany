//! Read the live rows of a table in their default order from an index.

use laravel::db::Transaction;

/// Without it, one page reads and sorts the rows of every table.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE INDEX data_table_rows_order ON public.data_table_rows (table_id, created_at, id)
         WHERE deleted_at IS NULL",
    )
    .unprepared()
    .await?;
    Ok(())
}
