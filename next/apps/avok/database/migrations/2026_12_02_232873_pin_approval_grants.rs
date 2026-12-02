//! Store the call fingerprint separately from the legacy administrator tool grants.

use laravel::db::AnyTransaction;

/// Existing rows keep their administrator-issued, tool-level scope. Index
/// runtime cards by slot because fresh tool claims must honor earlier answers.
/// PHP installs the same pin constraint before Avok adopts its database.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        r#"DO $pin$
         BEGIN
            IF NOT EXISTS (
                SELECT FROM pg_attribute
                WHERE attrelid = 'public.policy_grants'::regclass
                  AND attname = 'exact_call' AND NOT attisdropped
            ) THEN
                ALTER TABLE public.policy_grants ADD COLUMN exact_call varchar(64)
                    CONSTRAINT policy_grants_exact_call_check CHECK (exact_call ~ '^[0-9a-f]{64}$');
            ELSIF NOT EXISTS (
                SELECT FROM pg_attribute
                WHERE attrelid = 'public.policy_grants'::regclass
                  AND attname = 'exact_call' AND NOT attisdropped
                  AND format_type(atttypid, atttypmod) = 'character varying(64)'
                  AND NOT attnotnull AND NOT atthasdef
            ) THEN
                RAISE EXCEPTION 'policy_grants.exact_call must be nullable character varying(64) without a default';
            ELSIF NOT EXISTS (
                SELECT FROM pg_constraint
                WHERE conrelid = 'public.policy_grants'::regclass
                  AND conname = 'policy_grants_exact_call_check'
                  AND contype = 'c' AND convalidated
                  AND pg_get_constraintdef(oid) = $$CHECK (((exact_call)::text ~ '^[0-9a-f]{64}$'::text))$$
            ) THEN
                RAISE EXCEPTION 'policy_grants.exact_call requires policy_grants_exact_call_check to validate a lowercase 64-digit hexadecimal digest';
            END IF;
         END
         $pin$;
         CREATE INDEX IF NOT EXISTS approval_requests_runtime_slot_idx ON public.approval_requests (
            workspace_id,
            (tool_execution_context->'runtime'->>'run_id'),
            (tool_execution_context->'runtime'->>'surface'),
            (tool_execution_context->'runtime'->>'sequence')
         ) WHERE tool_execution_context->'runtime'->>'run_id' IS NOT NULL;"#,
    )
    .unprepared()
    .await?;
    Ok(())
}
