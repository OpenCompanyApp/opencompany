//! Durable, encrypted device challenges bound to their issuer and workspace.

use laravel::db::AnyTransaction;

/// Install the attempt table without altering the installation token format.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE public.codex_device_attempts (
            id uuid PRIMARY KEY,
            workspace_id uuid NOT NULL REFERENCES public.workspaces(id) ON DELETE CASCADE,
            issuer_id varchar(255) NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
            challenge text NOT NULL,
            expires_at timestamp(0) NOT NULL,
            next_poll_at timestamp(0) NOT NULL
        )",
    )
    .unprepared()
    .await?;
    Ok(())
}
