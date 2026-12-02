//! Receipt storage for retryable v1 commands.

use laravel::db::AnyTransaction;

/// Receipts identify the tenant even when the route has no tenant-owned result.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE public.api_request_replays (
            id varchar(64) PRIMARY KEY,
            workspace_id uuid NOT NULL REFERENCES public.workspaces(id) ON DELETE CASCADE,
            payload_hash varchar(64) NOT NULL,
            status integer NOT NULL,
            body json NOT NULL,
            expires_at timestamp(0) NOT NULL
         );
         CREATE INDEX api_request_replays_expiry ON public.api_request_replays (workspace_id, expires_at)",
    ).unprepared().await?;
    Ok(())
}
