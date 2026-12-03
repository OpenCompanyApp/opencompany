//! Link shared MCP definitions to the credential vault and store tool approvals.

use laravel::db::AnyTransaction;

/// Existing definitions have no pins. Credentials and pending attempts cascade
/// from their connection when a definition is removed or reconfigured.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.mcp_servers
             ADD COLUMN tool_pins jsonb NOT NULL DEFAULT '{}'::jsonb,
             ADD COLUMN trust_revision uuid NOT NULL DEFAULT gen_random_uuid(),
             ADD COLUMN oauth_configured boolean NOT NULL DEFAULT false,
             ADD CONSTRAINT mcp_servers_workspace_id_id_unique UNIQUE (workspace_id, id);
         ALTER TABLE public.connections
             ADD COLUMN mcp_server_id varchar(255) UNIQUE,
             ADD CONSTRAINT connections_workspace_id_id_unique UNIQUE (workspace_id, id),
             ADD CONSTRAINT connections_mcp_workspace_server_fk
                 FOREIGN KEY (workspace_id, mcp_server_id)
                 REFERENCES public.mcp_servers (workspace_id, id) ON DELETE CASCADE;
         CREATE TABLE public.mcp_oauth_attempts (
             id varchar(64) PRIMARY KEY,
             connection_id uuid NOT NULL,
             workspace_id uuid NOT NULL REFERENCES public.workspaces(id) ON DELETE CASCADE,
             actor_id varchar(255) NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
             session_digest varchar(64) NOT NULL,
             ciphertext text NOT NULL,
             expires_at timestamp(0) NOT NULL,
             FOREIGN KEY (workspace_id, connection_id) REFERENCES public.connections (workspace_id, id) ON DELETE CASCADE
         );
         CREATE INDEX mcp_oauth_attempts_expiry ON public.mcp_oauth_attempts (expires_at);",
    )
    .unprepared()
    .await?;
    Ok(())
}
