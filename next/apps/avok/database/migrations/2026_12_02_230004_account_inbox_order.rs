//! Preserve the PHP inbox order for imports and clean up recipients' items on account deletion.

use laravel::db::AnyTransaction;

/// Index the personal projection and release its foreign key when a confirmed
/// account deletion removes the recipient. Workspace event evidence is retained.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.notifications
            DROP CONSTRAINT notifications_user_id_foreign,
            ADD CONSTRAINT notifications_user_id_foreign
                FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE,
            ADD COLUMN inbox_at timestamp(0)
            GENERATED ALWAYS AS (COALESCE(created_at, TIMESTAMP '1970-01-01 00:00:00')) STORED;
         CREATE INDEX notifications_recipient_inbox
            ON public.notifications (workspace_id, user_id, inbox_at DESC, id DESC);",
    )
    .unprepared()
    .await?;
    Ok(())
}
