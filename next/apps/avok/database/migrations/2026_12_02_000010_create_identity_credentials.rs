//! Add Avok bearer and device credentials without touching legacy gateway keys.

use laravel::db::AnyTransaction;

/// Install the credential store on fresh and adopted PHP databases alike.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE public.identity_tokens (
            id uuid PRIMARY KEY,
            workspace_id uuid NOT NULL REFERENCES public.workspaces(id) ON DELETE CASCADE,
            user_id varchar(255) REFERENCES public.users(id) ON DELETE CASCADE,
            host_id uuid,
            kind varchar(16) NOT NULL,
            name varchar(100) NOT NULL,
            secret_hash varchar(64) NOT NULL UNIQUE,
            scopes jsonb NOT NULL,
            expires_at timestamptz NOT NULL,
            created_at timestamptz NOT NULL DEFAULT now(),
            revoked_at timestamptz,
            CHECK ((kind = 'personal' AND user_id IS NOT NULL AND host_id IS NULL) OR
                   (kind = 'host' AND host_id IS NOT NULL AND user_id IS NULL))
        )",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE INDEX identity_tokens_workspace_user_idx ON public.identity_tokens (workspace_id, user_id)",
    ).statement().await?;
    tx.query(
        "CREATE TABLE public.identity_device_grants (
            device_hash varchar(64) PRIMARY KEY,
            user_code_hash varchar(64) NOT NULL UNIQUE,
            workspace_id uuid NOT NULL REFERENCES public.workspaces(id) ON DELETE CASCADE,
            user_id varchar(255) REFERENCES public.users(id) ON DELETE CASCADE,
            scopes jsonb NOT NULL,
            expires_at timestamptz NOT NULL,
            next_poll_at timestamptz NOT NULL,
            denied_at timestamptz,
            poll_interval integer NOT NULL CHECK (poll_interval >= 5)
        )",
    )
    .statement()
    .await?;
    Ok(())
}
