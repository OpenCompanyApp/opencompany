//! Work lists for the scheduler. They return IDs only; the scoped repositories do the work.

use laravel::{db, str::Uuid};

/// Installation scheduler discovery. Return workspace IDs only, and perform
/// the actual repair through each workspace's scoped run repository.
pub(crate) async fn running_workspaces() -> laravel::Result<Vec<laravel::str::Uuid>> {
    let rows = laravel::db::query!(
        "SELECT DISTINCT workspace_id FROM public.agent_runs WHERE status = 'running'
         OR (status IN ('queued', 'retrying') AND dispatch_lease_epoch IS NOT NULL)"
    )
    .select()
    .await?;
    rows.iter().map(|row| row.try_get("workspace_id")).collect()
}

/// Scheduler worklist only. Refresh and expiry deletion use the scoped
/// integration repositories after establishing each workspace capability.
pub(crate) async fn mcp_maintenance_workspaces() -> laravel::Result<Vec<Uuid>> {
    let now = laravel::time::Timestamp::now();
    db::query!(
        "SELECT workspace_id FROM public.mcp_servers WHERE enabled AND workspace_id IS NOT NULL
         UNION SELECT workspace_id FROM public.mcp_oauth_attempts WHERE expires_at <= {now}"
    )
    .select()
    .await?
    .iter()
    .map(|row| row.try_get("workspace_id"))
    .collect()
}

/// Installation maintenance scans only expired trash IDs. The domain rechecks
/// the age and preset under the workspace's mutation lock before claiming.
pub(in crate::models) async fn expired_files(
    cutoff: laravel::time::Timestamp,
    after: &str,
) -> laravel::Result<Vec<(Uuid, String)>> {
    let rows = db::query!(
        "SELECT workspace_id, id FROM public.workspace_files
          WHERE deleted_at <= {cutoff} AND id > {after}
            AND (trash_batch_id IS NULL OR metadata::jsonb -> 'trash' ->> 'original_name' IS NOT NULL)
          ORDER BY id LIMIT 100"
    ).select().await?;
    rows.iter()
        .map(|row| Ok((row.try_get("workspace_id")?, row.try_get("id")?)))
        .collect()
}

/// Retire expired request receipts. The hash and encrypted payload never leave storage.
pub(in crate::models) async fn prune_api_replays(
    cutoff: laravel::time::Timestamp,
) -> laravel::Result<()> {
    db::query!("DELETE FROM public.api_request_replays WHERE expires_at <= {cutoff}")
        .statement()
        .await?;
    Ok(())
}

/// Installation scheduler discovery. Return workspace IDs only. The routine
/// repository rechecks each candidate slot under the tenant's write fence.
pub(crate) async fn due_routine_workspaces(
    now: laravel::time::Timestamp,
) -> laravel::Result<Vec<Uuid>> {
    let rows = db::query!(
        "SELECT DISTINCT workspace_id FROM public.routines
        WHERE is_active AND deleted_at IS NULL AND next_run_at <= {now}"
    )
    .select()
    .await?;
    rows.iter().map(|row| row.try_get("workspace_id")).collect()
}

/// Discover tenants with routine definitions eligible for retention review.
pub(crate) async fn routine_retention_workspaces(
    cutoff: laravel::time::Timestamp,
) -> laravel::Result<Vec<Uuid>> {
    db::query!("SELECT DISTINCT workspace_id FROM public.routines WHERE deleted_at <= {cutoff}")
        .select()
        .await?
        .iter()
        .map(|row| row.try_get("workspace_id"))
        .collect()
}

/// Maintenance enumerates only workspaces with table definitions past the
/// cutoff. Actual deletion goes through the scoped repository and policy.
pub(crate) async fn table_retention_workspaces(
    cutoff: laravel::time::civil::DateTime,
) -> laravel::Result<Vec<Uuid>> {
    db::query!("SELECT DISTINCT workspace_id FROM public.data_tables WHERE deleted_at <= {cutoff}")
        .select()
        .await?
        .iter()
        .map(|row| row.try_get("workspace_id"))
        .collect()
}
