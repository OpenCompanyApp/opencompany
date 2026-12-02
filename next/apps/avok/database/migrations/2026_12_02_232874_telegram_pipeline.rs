//! Queue metadata for the Telegram receipt inbox and delivery outbox.

use laravel::db::AnyTransaction;

/// Existing PHP receipts and deliveries retain their original states. Queue
/// workers select only rows with a due time assigned by Avok.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.telegram_update_receipts
             ADD COLUMN avok_event json,
             ADD COLUMN batch_key text,
             ADD COLUMN available_at timestamp(0);
         CREATE INDEX telegram_receipts_due ON public.telegram_update_receipts
             (workspace_id, integration_setting_id, available_at, id)
             WHERE status = 'received' AND available_at IS NOT NULL;
         CREATE INDEX telegram_receipts_batch ON public.telegram_update_receipts
             (workspace_id, integration_setting_id, batch_key, available_at, id)
             WHERE status = 'received' AND batch_key IS NOT NULL;
         ALTER TABLE public.telegram_message_mappings
             ADD COLUMN avok_sender_id text,
             ADD COLUMN avok_media json,
             ADD COLUMN media_state text,
             ADD COLUMN media_due_at timestamp(0),
             ADD COLUMN media_attempts integer NOT NULL DEFAULT 0;
         CREATE INDEX telegram_media_due ON public.telegram_message_mappings
             (workspace_id, integration_setting_id, media_due_at)
             WHERE media_state IN ('pending', 'capturing');
         -- Match the queue clock so a ready delivery is never rounded into
         -- the future and a rate-limited deadline is never rounded down.
         ALTER TABLE public.telegram_deliveries
             ADD COLUMN avok_key text,
             ADD COLUMN available_at timestamp(6);
         CREATE UNIQUE INDEX telegram_deliveries_avok_key ON public.telegram_deliveries
             (workspace_id, integration_setting_id, avok_key)
             WHERE avok_key IS NOT NULL;
         CREATE INDEX telegram_deliveries_due ON public.telegram_deliveries
             (workspace_id, integration_setting_id, available_at, id)
             WHERE avok_key IS NOT NULL AND status IN ('pending', 'sending');
         CREATE INDEX telegram_message_mappings_internal ON public.telegram_message_mappings
             (workspace_id, message_id, integration_setting_id);",
    )
    .unprepared()
    .await?;
    Ok(())
}
