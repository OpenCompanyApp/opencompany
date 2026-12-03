//! Keep the unchanged PHP write paths usable during the rollback window.

use laravel::db::AnyTransaction;

/// Install the compatibility writes without altering the frozen migrations.
/// Database constraints continue to validate the results of the triggers.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        r#"
        CREATE FUNCTION public.allocate_php_workspace_event_position() RETURNS trigger
        LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
        BEGIN
            -- Avok's explicit append takes the same row lock. Reserve the
            -- position in the event transaction so aborts rewind the counter.
            INSERT INTO public.workspace_event_logs AS log (workspace_id, position)
            VALUES (NEW.workspace_id, 1)
            ON CONFLICT (workspace_id) DO UPDATE SET position = log.position + 1
            RETURNING position INTO NEW.position;
            RETURN NEW;
        END;
        $$;
        CREATE TRIGGER allocate_php_workspace_event_position
        BEFORE INSERT ON public.workspace_events
        FOR EACH ROW WHEN (NEW.position IS NULL)
        EXECUTE FUNCTION public.allocate_php_workspace_event_position();

        -- Eloquent replicate() copies all loaded attributes except the key
        -- and timestamps. PostgreSQL rejects explicit values for a generated
        -- column before a trigger can replace them with the new row's value.
        ALTER TABLE public.tasks ALTER COLUMN routine_history_at DROP EXPRESSION;
        ALTER TABLE public.tasks ADD CONSTRAINT tasks_routine_history_at_derived
            CHECK (routine_history_at = coalesce(created_at, TIMESTAMP '1970-01-01'));
        CREATE FUNCTION public.derive_task_routine_history_at() RETURNS trigger
        LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
        BEGIN
            NEW.routine_history_at := coalesce(NEW.created_at, TIMESTAMP '1970-01-01');
            RETURN NEW;
        END;
        $$;
        CREATE TRIGGER derive_task_routine_history_at
        BEFORE INSERT OR UPDATE OF created_at, routine_history_at ON public.tasks
        FOR EACH ROW EXECUTE FUNCTION public.derive_task_routine_history_at();

        -- PHP updates status without lease fields. Leaving running revokes
        -- the inherited lease, fencing the former worker even across a retry.
        CREATE FUNCTION public.release_php_run_lease() RETURNS trigger
        LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
        BEGIN
            NEW.lease_token := NULL;
            NEW.lease_until_epoch := NULL;
            RETURN NEW;
        END;
        $$;
        CREATE TRIGGER release_php_run_lease
        BEFORE UPDATE OF status ON public.agent_runs
        FOR EACH ROW WHEN (
            OLD.status = 'running' AND NEW.status <> 'running'
            AND OLD.lease_token IS NOT NULL
            AND NEW.lease_token IS NOT DISTINCT FROM OLD.lease_token
            AND NEW.lease_until_epoch IS NOT DISTINCT FROM OLD.lease_until_epoch
        ) EXECUTE FUNCTION public.release_php_run_lease();

        -- Adopted databases already have PHP's revision. Install it on fresh
        -- Avok databases too, so both origins accept the same PHP documents.
        ALTER TABLE public.documents ADD COLUMN IF NOT EXISTS revision uuid NOT NULL
            DEFAULT '00000000-0000-0000-0000-000000000000';
        CREATE FUNCTION public.sync_rollback_document_tokens() RETURNS trigger
        LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
        BEGIN
            IF NEW.content_token IS DISTINCT FROM OLD.content_token THEN
                NEW.revision := gen_random_uuid();
            ELSIF NEW.revision IS DISTINCT FROM OLD.revision THEN
                NEW.content_token := encode(sha256(uuid_send(NEW.revision)), 'hex');
            END IF;
            RETURN NEW;
        END;
        $$;
        CREATE TRIGGER sync_rollback_document_tokens
        BEFORE UPDATE OF revision, content_token ON public.documents
        FOR EACH ROW EXECUTE FUNCTION public.sync_rollback_document_tokens();

        -- Keep dimensions in the per-width expression indexes. PHP writes
        -- vectors before attempting its own optional legacy index setup.
        CREATE OR REPLACE FUNCTION public.prepare_memory_vector(dims integer) RETURNS void
        LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
        DECLARE
            typmod integer;
            index_name text := 'document_chunks_vector_' || dims || '_idx';
        BEGIN
            IF dims < 1 OR dims > 16000 THEN
                RAISE EXCEPTION 'Invalid embedding dimensions';
            END IF;
            SELECT atttypmod INTO typmod FROM pg_attribute
             WHERE attrelid = 'public.document_chunks'::regclass AND attname = 'embedding';
            -- PHP may have reinstalled its legacy index during rollback.
            IF typmod > 0 AND typmod <> dims THEN
                DROP INDEX IF EXISTS public.document_chunks_embedding_idx;
                ALTER TABLE public.document_chunks ALTER COLUMN embedding TYPE public.vector;
            END IF;
            IF dims <= 2000 AND to_regclass('public.' || index_name) IS NULL THEN
                EXECUTE format('CREATE INDEX %I ON public.document_chunks USING hnsw
                    (((CASE WHEN public.vector_dims(embedding) = %s THEN embedding END)::public.vector(%s))
                    public.vector_cosine_ops)', index_name, dims, dims);
            END IF;
        END $$;

        DO $unpin$
        DECLARE
            typmod integer;
        BEGIN
            SELECT atttypmod INTO typmod FROM pg_attribute
             WHERE attrelid = 'public.document_chunks'::regclass AND attname = 'embedding';
            IF typmod > 0 THEN
                DROP INDEX IF EXISTS public.document_chunks_embedding_idx;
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
