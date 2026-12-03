//! Preserve new content revisions independently of second-resolution timestamps.

use laravel::db::AnyTransaction;

/// A null token represents a document last saved by PHP.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("ALTER TABLE public.documents ADD COLUMN content_token varchar(64)")
        .unprepared()
        .await?;
    Ok(())
}
