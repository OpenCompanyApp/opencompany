//! Preserve the SPA's template usage counter when adopting the PHP schema.

use laravel::db::AnyTransaction;

/// Install the PHP-compatible field for databases created from the baseline.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("ALTER TABLE public.list_templates ADD COLUMN IF NOT EXISTS usage_count integer DEFAULT 0 NOT NULL")
        .unprepared().await?;
    Ok(())
}
