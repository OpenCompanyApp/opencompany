//! Link uploads to workspace Files, retaining read support for PHP attachments.

use laravel::db::AnyTransaction;

/// New files are private to the placement's document policy. Existing
/// attachments have no File link and keep their original, scoped disk path.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.workspace_files
            ADD COLUMN document_attachment_only boolean NOT NULL DEFAULT false;
         ALTER TABLE public.document_attachments
            ADD COLUMN file_id varchar(255) REFERENCES public.workspace_files(id) ON DELETE CASCADE;
         CREATE UNIQUE INDEX document_attachments_file_id ON public.document_attachments(file_id)
            WHERE file_id IS NOT NULL",
    )
    .unprepared()
    .await?;
    Ok(())
}
