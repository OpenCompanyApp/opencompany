//! Membership roster, invitation management and the editable tenant root.

use laravel::{
    Result,
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use serde::Serialize;

use crate::models::{
    global_tables,
    tables_lists_page::Page,
    workspace_scope::{Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope},
};

// The identity redemption query uses a seven-day interval on UTC timestamps.
pub(crate) const INVITATION_TTL_HOURS: i64 = 7 * 24;

/// A human membership. Owner status derives from the workspace, never from this row.
#[model(table = "workspace_members")]
pub struct Member {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub user_id: String,
    pub role: String,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for Member {
    type Owner = Direct;
}
impl WorkspaceOwned for Member {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// The invitation row used by identity's token acceptance. The token must
/// never be serialized into list responses, audit data or plaintext receipts.
#[model(table = "workspace_invitations")]
pub struct Invitation {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub email: String,
    pub role: String,
    #[serde(skip)]
    pub token: String,
    pub inviter_id: String,
    pub accepted_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl ScopedModel for Invitation {
    type Owner = Direct;
}
impl WorkspaceOwned for Invitation {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// The authorized workspace is its own owner. Workspace discovery and
/// bootstrap remain in identity, which can resolve a workspace before scope.
#[model(table = "workspaces")]
pub struct Profile {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub icon: String,
    pub color: String,
    pub owner_id: Option<String>,
    pub governance_preset: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for Profile {
    type Owner = Direct;
}
impl WorkspaceOwned for Profile {
    const WORKSPACE: Column<Self, Uuid> = Self::id;
}

/// Public roster entry. The account is loaded only using a scoped membership.
#[derive(Serialize)]
pub(crate) struct RosterEntry {
    id: Uuid,
    user_id: String,
    name: String,
    email: Option<String>,
    avatar: Option<String>,
    role: String,
}

/// Resolve display identity only for a member already loaded in this workspace.
pub(crate) async fn roster_entry(
    scope: &WorkspaceScope,
    row: Member,
    owner: Option<&str>,
) -> Result<RosterEntry> {
    if scope.id() != row.workspace_id {
        return Err(laravel::abort(404));
    }
    let user = global_tables::account(&row.user_id)
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    let role = if owner == Some(row.user_id.as_str()) {
        "owner".into()
    } else {
        row.role
    };
    Ok(RosterEntry {
        id: row.id,
        user_id: row.user_id,
        name: user.name,
        email: user.email,
        avatar: user.avatar,
        role,
    })
}

/// List memberships by stable ID. A cursor can traverse in either direction.
pub(crate) async fn members(
    scope: &WorkspaceScope,
    limit: u32,
    cursor: Option<&str>,
) -> Result<Page<Member>> {
    super::page(
        scope.query::<Member>(),
        limit,
        cursor,
        Member::id.expr(),
        false,
        |row| (row.id, row.id),
    )
    .await
}

/// Persist a non-owner membership role inside the caller’s transaction.
pub(crate) async fn set_role(scope: &WorkspaceScope, id: Uuid, role: &str) -> Result<Member> {
    let changes = ScopedChanges::default()
        .set(Member::role, role)?
        .set(Member::updated_at, Some(laravel::now().timestamp()))?;
    WorkspaceScope::update(scope, id, changes).await?;
    scope.find(id).await?.ok_or_else(|| laravel::abort(404))
}

/// List pending rows, including expired ones which can still be revoked.
pub(crate) async fn invitations(
    scope: &WorkspaceScope,
    limit: u32,
    cursor: Option<&str>,
) -> Result<Page<Invitation>> {
    super::page(
        scope
            .query::<Invitation>()
            .filter(Invitation::accepted_at.is_null()),
        limit,
        cursor,
        Invitation::id.expr(),
        false,
        |row| (row.id, row.id),
    )
    .await
}

/// Issue using the same token format and expiry rule that identity accepts.
pub(crate) async fn issue(
    scope: &WorkspaceScope,
    email: &str,
    role: &str,
    issuer: &str,
    token: &str,
) -> Result<Invitation> {
    let now = laravel::now().timestamp();
    let changes = ScopedChanges::default()
        .set(Invitation::email, email)?
        .set(Invitation::role, role)?
        .set(Invitation::inviter_id, issuer)?
        .set(Invitation::token, token)?
        .set(Invitation::created_at, now)?
        .set(Invitation::updated_at, now)?;
    WorkspaceScope::create(scope, Uuid::new_v4(), (), changes)
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Resolve duplicates without exposing any other workspace’s memberships.
pub(crate) async fn invitation_conflict(
    scope: &WorkspaceScope,
    email: &str,
) -> Result<Option<&'static str>> {
    use laravel::time::ToSpan;

    if let Some(account) = global_tables::account_by_email(email).await?
        && scope
            .query::<Member>()
            .filter(Member::user_id.eq(account.id))
            .exists()
            .await?
    {
        return Ok(Some("User is already a member."));
    }
    let cutoff = laravel::now()
        .timestamp()
        .checked_sub(INVITATION_TTL_HOURS.hours())?;
    if scope
        .query::<Invitation>()
        .filter(Invitation::accepted_at.is_null())
        .filter(Invitation::email.like(super::escape_like(email)))
        .filter(Invitation::created_at.gt(cutoff))
        .exists()
        .await?
    {
        return Ok(Some("An invitation is already pending for this email."));
    }
    Ok(None)
}

/// Fetch the root through the authorized scope.
pub(crate) async fn profile_row(scope: &WorkspaceScope) -> Result<Profile> {
    scope
        .find::<Profile>(scope.id())
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Fetch the current profile and derive the effective preset from tenant membership.
pub(crate) async fn profile(scope: &WorkspaceScope) -> Result<serde_json::Value> {
    let row = profile_row(scope).await?;
    let preset = match row.governance_preset.as_deref() {
        Some(preset @ ("personal" | "team" | "company")) => preset,
        _ if scope.query::<Member>().count().await? <= 1 => "personal",
        _ => "team",
    };
    Ok(serde_json::json!({
        "id":row.id, "name":row.name, "slug":row.slug, "icon":row.icon, "color":row.color,
        "owner_id":row.owner_id, "preset":preset, "governance_preset":row.governance_preset,
        "created_at":row.created_at.map_or_else(|| "1970-01-01T00:00:00Z".into(), |at| at.to_string()),
    }))
}

/// Typed patch whose outer preset option distinguishes omission from clearing.
#[derive(Default)]
pub(crate) struct ProfilePatch {
    pub name: Option<String>,
    pub slug: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub preset: Option<Option<String>>,
}

/// Update metadata in the workspace transaction without modifying grants.
pub(crate) async fn update_profile(scope: &WorkspaceScope, patch: ProfilePatch) -> Result<()> {
    let mut changes =
        ScopedChanges::default().set(Profile::updated_at, Some(laravel::now().timestamp()))?;
    for (column, field) in [
        (Profile::name, patch.name),
        (Profile::slug, patch.slug),
        (Profile::icon, patch.icon),
        (Profile::color, patch.color),
    ] {
        if let Some(value) = field {
            changes = changes.set(column, value)?;
        }
    }
    if let Some(preset) = patch.preset {
        changes = changes.set(Profile::governance_preset, preset)?;
    }
    WorkspaceScope::update(scope, scope.id(), changes).await?;
    Ok(())
}

/// Remove an already authorized member within a serialized workspace transition.
pub(crate) async fn remove(scope: &WorkspaceScope, id: Uuid) -> Result<()> {
    WorkspaceScope::delete::<Member>(scope, id).await?;
    Ok(())
}

/// Resolve an unaccepted invitation, concealing foreign and redeemed rows.
pub(crate) async fn pending(scope: &WorkspaceScope, id: Uuid) -> Result<Invitation> {
    scope
        .find::<Invitation>(id)
        .await?
        .filter(|row| row.accepted_at.is_none())
        .ok_or_else(|| laravel::abort(404))
}

/// Coordinate deletion with the row lock held by invitation acceptance.
pub(crate) async fn revoke(scope: &WorkspaceScope, id: Uuid) -> Result<()> {
    scope
        .lock::<Invitation>(id)
        .await?
        .filter(|row| row.accepted_at.is_none())
        .ok_or_else(|| laravel::abort(404))?;
    WorkspaceScope::delete::<Invitation>(scope, id).await?;
    Ok(())
}
