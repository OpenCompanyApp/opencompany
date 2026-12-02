//! Index the recipient's inbox, preserving the PHP order for undated imports.

use laravel::db::AnyTransaction;

/// Give each row a non-null key for chronological cursor traversal.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.notifications ADD COLUMN inbox_at timestamp(0)
            GENERATED ALWAYS AS (COALESCE(created_at, TIMESTAMP '1970-01-01 00:00:00')) STORED;
         CREATE INDEX notifications_recipient_inbox
            ON public.notifications (workspace_id, user_id, inbox_at DESC, id DESC);",
    )
    .unprepared()
    .await?;
    Ok(())
}
