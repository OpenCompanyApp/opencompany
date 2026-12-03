//! Retire PHP write compatibility after the Avok cutover.

use laravel::db::AnyTransaction;

/// Keep the invariants Avok needs for events, leases, routine history and
/// approvals. Remove only the write adapters for a retired PHP process.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        r#"
        DROP TRIGGER allocate_php_workspace_event_position ON public.workspace_events;
        DROP FUNCTION public.allocate_php_workspace_event_position();

        -- Avok settles runs and clears their lease in the same update.
        -- agent_runs_lease_shape rejects stale leases on non-running rows.
        DROP TRIGGER release_php_run_lease ON public.agent_runs;
        DROP FUNCTION public.release_php_run_lease();

        -- Keep derive_task_routine_history_at and its CHECK. Avok depends on
        -- this cursor key, and keeping it avoids rewriting the tasks table.

        -- The content token belongs to Avok. Existing tokens remain valid
        -- across this migration, including any created by the old trigger.
        DROP TRIGGER sync_rollback_document_tokens ON public.documents;
        DROP FUNCTION public.sync_rollback_document_tokens();
        ALTER TABLE public.documents DROP COLUMN revision;

        -- The Work resolver locks the approval, checks distinct reviewers
        -- and the administrator requirement, and records the decision before
        -- marking it approved. Existing trash types and decisions still apply.
        DROP TRIGGER enforce_approval_quorum ON public.approval_requests;
        DROP FUNCTION public.enforce_approval_quorum();

        -- Avok supports different model widths across workspaces. Keep the
        -- per-width indexes and remove the runtime DDL for PHP's legacy pin.
        CREATE OR REPLACE FUNCTION public.prepare_memory_vector(dims integer) RETURNS void
        LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
        DECLARE
            index_name text := 'document_chunks_vector_' || dims || '_idx';
        BEGIN
            IF dims < 1 OR dims > 16000 THEN
                RAISE EXCEPTION 'Invalid embedding dimensions';
            END IF;
            IF dims <= 2000 AND to_regclass('public.' || index_name) IS NULL THEN
                EXECUTE format('CREATE INDEX %I ON public.document_chunks USING hnsw
                    (((CASE WHEN public.vector_dims(embedding) = %s THEN embedding END)::public.vector(%s))
                    public.vector_cosine_ops)', index_name, dims, dims);
            END IF;
        END $$;

        -- An installation that used PHP during the rollback window can have
        -- restored the legacy pin after the original unpin migration ran.
        DO $unpin$
        DECLARE
            typmod integer;
        BEGIN
            SELECT atttypmod INTO typmod FROM pg_attribute
             WHERE attrelid = 'public.document_chunks'::regclass AND attname = 'embedding';
            DROP INDEX IF EXISTS public.document_chunks_embedding_idx;
            IF typmod > 0 THEN
                ALTER TABLE public.document_chunks ALTER COLUMN embedding TYPE public.vector;
                PERFORM public.prepare_memory_vector(typmod);
            END IF;
        END
        $unpin$;
        "#,
    )
    .unprepared()
    .await?;
    Ok(())
}
