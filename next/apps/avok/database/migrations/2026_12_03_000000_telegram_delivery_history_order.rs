//! Add a non-null cursor key for Telegram delivery history.

use laravel::db::AnyTransaction;

/// Preserve legacy timestamps. Delivery history filters out undated rows
/// before ordering, so the fallback exists only to make the cursor key total.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.telegram_deliveries
         ADD COLUMN delivery_history_at timestamp(0)
         GENERATED ALWAYS AS (COALESCE(created_at, TIMESTAMP '1970-01-01 00:00:00')) STORED NOT NULL",
    )
    .unprepared()
    .await?;
    Ok(())
}
