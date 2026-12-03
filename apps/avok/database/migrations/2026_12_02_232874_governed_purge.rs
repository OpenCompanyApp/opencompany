//! Add the shared Work and trash lifecycle fields for governed purge.

use laravel::db::AnyTransaction;

/// Use the same columns as the PHP application so pending decisions can be
/// carried across cutover.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.approval_requests
            ADD COLUMN IF NOT EXISTS expires_at timestamp(0),
            ADD COLUMN IF NOT EXISTS purge_completed_at timestamp(0),
            DROP CONSTRAINT approval_requests_status_check;
         ALTER TABLE public.approval_requests
            ADD CONSTRAINT approval_requests_status_check CHECK (status IN ('pending', 'approved', 'rejected', 'expired'));
         -- The adoption verifier already checked the PHP constraint. Keep it
         -- intact, including a newer trash type and existing proposal rows.
         DO $purge_type$
         BEGIN
             IF NOT EXISTS (
                 SELECT 1 FROM pg_constraint
                 WHERE conrelid = 'public.approval_requests'::regclass
                     AND conname = 'approval_requests_type_check'
                     AND pg_get_constraintdef(oid) LIKE '%''purge''%'
             ) THEN
                 ALTER TABLE public.approval_requests DROP CONSTRAINT approval_requests_type_check;
                 ALTER TABLE public.approval_requests ADD CONSTRAINT approval_requests_type_check
                     CHECK (type IN ('budget', 'action', 'spawn', 'access', 'purge'));
             END IF;
         END
         $purge_type$;
         CREATE INDEX IF NOT EXISTS approval_expiry ON public.approval_requests (status, expires_at);
         ALTER TABLE public.data_tables ADD COLUMN IF NOT EXISTS purge_approval_id varchar(255) REFERENCES public.approval_requests(id) ON DELETE SET NULL;
         ALTER TABLE public.workspace_files ADD COLUMN IF NOT EXISTS purge_approval_id varchar(255) REFERENCES public.approval_requests(id) ON DELETE SET NULL;
         ALTER TABLE public.routines ADD COLUMN IF NOT EXISTS purge_approval_id varchar(255) REFERENCES public.approval_requests(id) ON DELETE SET NULL;",
    )
    .unprepared()
    .await?;
    Ok(())
}
