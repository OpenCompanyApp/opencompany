//! Store the call fingerprint separately from the legacy administrator tool grants.

use laravel::db::AnyTransaction;

/// Existing rows keep their administrator-issued, tool-level scope. Index
/// runtime cards by slot because fresh tool claims must honor earlier answers.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.policy_grants ADD COLUMN exact_call varchar(64)
         CHECK (exact_call ~ '^[0-9a-f]{64}$');
         CREATE INDEX approval_requests_runtime_slot_idx ON public.approval_requests (
            workspace_id,
            (tool_execution_context->'runtime'->>'run_id'),
            (tool_execution_context->'runtime'->>'surface'),
            (tool_execution_context->'runtime'->>'sequence')
         ) WHERE tool_execution_context->'runtime'->>'run_id' IS NOT NULL;",
    )
    .unprepared()
    .await?;
    Ok(())
}
