//! Give every workspace one folder its agents may write documents in.

use laravel::db::AnyTransaction;

/// The composite key keeps the folder in its own workspace. Purging the folder
/// clears the reference, which leaves agents with their explicit grants only.
/// Existing workspaces get the folder in the name of their owner or, without
/// one, of an administrator. A workspace without either is left as it is.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.workspaces ADD COLUMN shared_document_folder_id varchar(255);
         ALTER TABLE public.workspaces ADD CONSTRAINT workspaces_shared_document_folder
            FOREIGN KEY (id, shared_document_folder_id)
            REFERENCES public.documents (workspace_id, id)
            ON DELETE SET NULL (shared_document_folder_id);

         WITH authors AS (
            SELECT w.id AS workspace_id, COALESCE(owner.id, (
                SELECT m.user_id FROM public.workspace_members m
                WHERE m.workspace_id = w.id AND m.role = 'admin'
                ORDER BY m.created_at NULLS LAST, m.user_id LIMIT 1
            )) AS author_id
            FROM public.workspaces w LEFT JOIN public.users owner ON owner.id = w.owner_id
         ), folders AS (
            INSERT INTO public.documents
                (id, workspace_id, title, content, author_id, is_folder, created_at, updated_at)
            SELECT gen_random_uuid()::text, workspace_id, 'Shared', '', author_id, true,
                   timezone('UTC', now()), timezone('UTC', now())
            FROM authors WHERE author_id IS NOT NULL
            RETURNING workspace_id, id
         )
         UPDATE public.workspaces w SET shared_document_folder_id = folders.id
         FROM folders WHERE folders.workspace_id = w.id",
    )
    .unprepared()
    .await?;
    Ok(())
}
