//! Reconcile schema differences left by the two original installation paths.

use laravel::db::AnyTransaction;

/// Use the same Work read indexes and reference rules on both paths.
/// Preserve legacy replay bodies, staged uploads, and historical purge links.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        r#"
        CREATE TABLE IF NOT EXISTS public.work_request_replays (
            scope_hash varchar(64) PRIMARY KEY,
            payload_hash varchar(64) NOT NULL,
            body text NOT NULL,
            expires_at timestamp(0) NOT NULL,
            status smallint NOT NULL DEFAULT '201'::smallint,
            headers json,
            encrypted_body boolean NOT NULL DEFAULT false
        );
        CREATE INDEX IF NOT EXISTS work_request_replays_expires_at_index
            ON public.work_request_replays (expires_at);

        ALTER TABLE public.message_attachments ALTER COLUMN message_id DROP NOT NULL;
        DO $attachments$
        BEGIN
            IF NOT EXISTS (
                SELECT FROM pg_constraint
                WHERE conrelid = 'public.message_attachments'::regclass
                    AND conname = 'message_attachments_channel_id_foreign'
            ) THEN
                ALTER TABLE public.message_attachments
                    ADD COLUMN channel_id varchar(255),
                    ADD CONSTRAINT message_attachments_channel_id_foreign
                        FOREIGN KEY (channel_id) REFERENCES public.channels(id) ON DELETE CASCADE;
            END IF;
        END
        $attachments$;
        CREATE INDEX IF NOT EXISTS message_attachments_channel_id_index
            ON public.message_attachments (channel_id);

        CREATE INDEX IF NOT EXISTS work_agent_runs_page
            ON public.agent_runs (workspace_id, created_at, id);
        CREATE INDEX IF NOT EXISTS work_approvals_page
            ON public.approval_requests (workspace_id, created_at, id);
        CREATE INDEX IF NOT EXISTS work_tasks_page
            ON public.tasks (workspace_id, parent_task_id, created_at, id);
        CREATE INDEX IF NOT EXISTS work_task_steps_page
            ON public.task_steps (task_id, created_at);
        CREATE INDEX IF NOT EXISTS routines_workspace_id_deleted_at_id_index
            ON public.routines (workspace_id, deleted_at, id);
        CREATE INDEX IF NOT EXISTS workspace_files_workspace_id_deleted_at_id_index
            ON public.workspace_files (workspace_id, deleted_at, id);
        -- Avok pages on its non-null created_at via chat_messages_history.
        DROP INDEX IF EXISTS public.messages_effective_time_page_idx;

        -- The PHP schema admitted dangling links. Preserve historical values
        -- and enforce the FK on new references and on deletion of approvals.
        ALTER TABLE public.data_tables DROP CONSTRAINT IF EXISTS data_tables_purge_approval_id_fkey,
            ADD CONSTRAINT data_tables_purge_approval_id_fkey
                FOREIGN KEY (purge_approval_id) REFERENCES public.approval_requests(id)
                    ON DELETE SET NULL NOT VALID;
        ALTER TABLE public.routines DROP CONSTRAINT IF EXISTS routines_purge_approval_id_fkey,
            ADD CONSTRAINT routines_purge_approval_id_fkey
                FOREIGN KEY (purge_approval_id) REFERENCES public.approval_requests(id)
                    ON DELETE SET NULL NOT VALID;
        ALTER TABLE public.workspace_files DROP CONSTRAINT IF EXISTS workspace_files_purge_approval_id_fkey,
            ADD CONSTRAINT workspace_files_purge_approval_id_fkey
                FOREIGN KEY (purge_approval_id) REFERENCES public.approval_requests(id)
                    ON DELETE SET NULL NOT VALID;
        "#,
    )
    .unprepared()
    .await?;
    Ok(())
}
