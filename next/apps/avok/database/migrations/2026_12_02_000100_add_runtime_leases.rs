//! Add durable lease fencing to the existing agent-run control plane.

use laravel::db::AnyTransaction;

/// PHP rows have no Rust lease. The reconciler handles abandoned pre-cutover runs.
pub async fn migrate(transaction: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    transaction
        .query(
            "ALTER TABLE public.agent_runs
                ADD COLUMN lease_token uuid,
                ADD COLUMN runtime_journal text,
                ADD COLUMN dispatch_lease_epoch bigint,
                ADD COLUMN resume_attempt boolean NOT NULL DEFAULT false,
                ADD COLUMN lease_until_epoch bigint,
                ADD CONSTRAINT agent_runs_lease_shape CHECK (
                    (lease_token IS NULL AND lease_until_epoch IS NULL)
                    OR (lease_token IS NOT NULL AND lease_until_epoch IS NOT NULL AND status = 'running')
                );
             CREATE UNIQUE INDEX agent_runs_one_live_lease
                ON public.agent_runs (workspace_id, agent_id)
                WHERE lease_token IS NOT NULL;",
        )
        .unprepared()
        .await?;
    Ok(())
}
