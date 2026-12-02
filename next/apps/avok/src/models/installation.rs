//! Installation-wide account facts exposed by the public client configuration.

/// Return two existence flags only. Humans are installation accounts, even
/// though the shared users table also stores agents. Workspaces are tenants
/// themselves. This read reveals no account or workspace identity.
pub(crate) async fn account_flags() -> laravel::Result<(bool, bool)> {
    let row = laravel::db::query!(
        "SELECT NOT EXISTS (SELECT 1 FROM public.users WHERE type = 'human') AS setup_required,
                NOT EXISTS (SELECT 1 FROM public.workspaces) AS registration_open"
    )
    .select_one()
    .await?
    .ok_or_else(|| laravel::Error::msg("Account flag query returned no result."))?;
    Ok((
        row.try_get("setup_required")?,
        row.try_get("registration_open")?,
    ))
}
