//! Enforce scope on cascading document and comment hierarchies.

use laravel::db::AnyTransaction;

/// A descendant reached through a cascade must belong to the same workspace
/// or document as its parent. Validate inherited rows before enabling purge.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE public.documents
            ADD CONSTRAINT documents_workspace_key UNIQUE (workspace_id, id);
         ALTER TABLE public.documents
            DROP CONSTRAINT documents_parent_id_foreign,
            ADD CONSTRAINT documents_scoped_parent FOREIGN KEY (workspace_id, parent_id)
                REFERENCES public.documents (workspace_id, id) ON DELETE CASCADE;
         ALTER TABLE public.document_comments
            ADD CONSTRAINT document_comments_document_key UNIQUE (document_id, id);
         ALTER TABLE public.document_comments
            DROP CONSTRAINT document_comments_parent_id_foreign,
            ADD CONSTRAINT document_comments_scoped_parent FOREIGN KEY (document_id, parent_id)
                REFERENCES public.document_comments (document_id, id) ON DELETE CASCADE",
    )
    .unprepared()
    .await?;
    Ok(())
}
