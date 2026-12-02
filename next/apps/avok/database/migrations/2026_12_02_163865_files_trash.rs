//! Persist a purge claim across storage failures and enforce same-tenant file trees.

use laravel::db::AnyTransaction;

/// Keep historical versions and derive their owner from the existing file
/// foreign key. PHP stored the redundant version workspace ID as text.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.workspace_files
            ADD COLUMN IF NOT EXISTS purge_started_at timestamp(0);
        UPDATE public.workspace_files f SET parent_id = NULL FROM public.workspace_files p
            WHERE f.parent_id = p.id AND f.workspace_id <> p.workspace_id;
        ALTER TABLE public.workspace_files DROP CONSTRAINT workspace_files_parent_id_foreign,
            ADD FOREIGN KEY (parent_id, workspace_id)
                REFERENCES public.workspace_files (id, workspace_id) ON DELETE CASCADE;
        UPDATE public.workspace_file_versions v SET workspace_id = f.workspace_id::text
            FROM public.workspace_files f
            WHERE f.id = v.workspace_file_id AND v.workspace_id <> f.workspace_id::text;
        ALTER TABLE public.workspace_file_versions
            ALTER COLUMN workspace_id TYPE uuid USING workspace_id::uuid,
            DROP CONSTRAINT workspace_file_versions_workspace_file_id_foreign,
            ADD CONSTRAINT workspace_file_versions_scoped_file_foreign
                FOREIGN KEY (workspace_file_id, workspace_id)
                REFERENCES public.workspace_files (id, workspace_id) ON DELETE CASCADE;"
    ).unprepared().await?;
    Ok(())
}
