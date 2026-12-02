//! Persist a purge claim across storage failures and enforce same-tenant file trees.

use laravel::db::AnyTransaction;

/// Keep historical rows while removing invalid cross-workspace file references.
/// The composite keys prevent a file delete from cascading into another tenant.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.workspace_files
            ADD COLUMN IF NOT EXISTS purge_started_at timestamp(0);
        UPDATE public.workspace_files f SET parent_id = NULL FROM public.workspace_files p
            WHERE f.parent_id = p.id AND f.workspace_id <> p.workspace_id;
        ALTER TABLE public.workspace_files DROP CONSTRAINT workspace_files_parent_id_foreign,
            ADD FOREIGN KEY (parent_id, workspace_id)
                REFERENCES public.workspace_files (id, workspace_id) ON DELETE CASCADE;
        ALTER TABLE public.workspace_file_versions DROP CONSTRAINT workspace_file_versions_workspace_file_id_foreign;
        ALTER TABLE public.workspace_file_versions
            ADD FOREIGN KEY (workspace_file_id, workspace_id)
                REFERENCES public.workspace_files (id, workspace_id) ON DELETE CASCADE NOT VALID;"
    ).unprepared().await?;
    Ok(())
}
