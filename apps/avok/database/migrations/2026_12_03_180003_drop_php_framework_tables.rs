//! Remove retired PHP framework state after fresh install or adoption.

use laravel::db::AnyTransaction;

/// Drop only the framework tables replaced by Avok's configured stores or
/// retired with Telescope. Keep the migration ledger and password resets,
/// which Avok uses. Restrict drops so an unexpected dependency aborts safely.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "DROP TABLE public.cache, public.cache_locks, public.failed_jobs,
            public.job_batches, public.jobs, public.sessions, public.telescope_entries,
            public.telescope_entries_tags, public.telescope_monitoring RESTRICT",
    )
    .unprepared()
    .await?;
    Ok(())
}
