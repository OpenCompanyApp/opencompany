//! Support the v1 profile field sizes and durable agent creation retry receipts.

use laravel::db::AnyTransaction;

/// Store receipts independently of agent deletion, scoped to the creator and workspace.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    for statement in [
        "ALTER TABLE public.users ALTER COLUMN current_task TYPE text,
                                 ALTER COLUMN sleeping_reason TYPE varchar(500)",
        "CREATE TABLE public.agent_creation_receipts (
            id uuid PRIMARY KEY,
            workspace_id uuid NOT NULL REFERENCES public.workspaces(id) ON DELETE CASCADE,
            actor_id varchar(255) NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
            replay_key varchar(128) NOT NULL,
            fingerprint varchar(64) NOT NULL,
            response jsonb NOT NULL,
            expires_at timestamp NOT NULL,
            UNIQUE (workspace_id, actor_id, replay_key)
        )",
    ] {
        tx.query(statement).unprepared().await?;
    }
    Ok(())
}
