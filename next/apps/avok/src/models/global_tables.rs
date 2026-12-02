//! Reviewed installation-wide table access. Add an operation here only when its scope
//! cannot be expressed as workspace ownership, and explain the predicate and projection.
//!
//! - `users`: the human subset represents installation accounts. Agent rows are workspace-owned.
//! - `workspaces`: the roots of tenant ownership. Lookup requires an explicit membership predicate.
//! - `workspace_members`: access before a scope exists is limited to resolving that exact actor and tenant.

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

/// Resolve a server-side session only if its human account still exists.
/// The identifier is a bound parameter and no account attributes are returned.
pub(crate) async fn human_exists(id: &str) -> laravel::Result<bool> {
    Ok(
        laravel::db::query!("SELECT 1 FROM public.users WHERE id = {id} AND type = 'human'")
            .select_one()
            .await?
            .is_some(),
    )
}

/// Load the minimal workspace facts at the pre-scope boundary. The query
/// selects only the named human's membership of the named workspace.
pub(crate) async fn workspace_facts(
    actor_id: &str,
    workspace_id: laravel::str::Uuid,
) -> laravel::Result<
    Option<(
        opencompany_authz::facts::Workspace,
        opencompany_authz::facts::MemberRole,
    )>,
> {
    use opencompany_authz::{
        facts::{MemberRole, Workspace},
        policy::Preset,
    };

    let row = laravel::db::query!(
        "SELECT w.owner_id, m.role, COALESCE(
            CASE WHEN w.governance_preset IN ('personal', 'team', 'company') THEN w.governance_preset END,
            CASE WHEN EXISTS (
                SELECT 1 FROM public.workspace_members other
                WHERE other.workspace_id = w.id AND other.user_id <> m.user_id
            ) THEN 'team' ELSE 'personal' END
         ) AS preset
         FROM public.workspace_members m
         JOIN public.workspaces w ON w.id = m.workspace_id
         JOIN public.users u ON u.id = m.user_id AND u.type = 'human'
         WHERE m.user_id = {actor_id} AND m.workspace_id = {workspace_id}"
    )
    .select_one()
    .await?;
    let Some(row) = row else { return Ok(None) };
    let preset = match row.try_get::<String>("preset")?.as_str() {
        "personal" => Preset::Personal,
        "company" => Preset::Company,
        _ => Preset::Team,
    };
    let role = match row.try_get::<String>("role")?.as_str() {
        "admin" => MemberRole::Admin,
        "approver" => MemberRole::Approver,
        "member" => MemberRole::Member,
        "viewer" => MemberRole::Viewer,
        _ => MemberRole::Unknown,
    };
    Ok(Some((
        Workspace {
            id: workspace_id.to_string(),
            owner_id: row.try_get("owner_id")?,
            preset,
        },
        role,
    )))
}
