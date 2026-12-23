//! Reviewed installation and tenant-root operations that need fixed SQL.
//!
//! Human accounts and presented credentials are resolved before a scope exists.
//! Membership discovery always binds the actor. Tenant projections and audit
//! writes take an authorized scope or a root created in the same transaction.

use laravel::{
    db::{self, FromRow},
    str::Uuid,
};
use serde::Serialize;

use super::{accounts::Account, workspace_scope::WorkspaceScope};
use crate::{
    domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog},
    http::auth::tokens::{NewToken, TokenMetadata, TokenRecord},
};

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

/// Load one human account by the installation-wide authenticated ID.
pub(crate) async fn account(id: &str) -> laravel::Result<Option<Account>> {
    db::query!("SELECT id, name, email, avatar, password, remember_token,
                to_char(email_verified_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS verified,
                to_char(COALESCE(created_at, TIMESTAMP '1970-01-01'), 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created
                FROM public.users WHERE type = 'human' AND id = {id}")
        .select_one_as().await
}

/// Login and invitation discovery may look up a human by normalized email.
pub(crate) async fn account_by_email(email: &str) -> laravel::Result<Option<Account>> {
    db::query!("SELECT id, name, email, avatar, password, remember_token,
                to_char(email_verified_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS verified,
                to_char(COALESCE(created_at, TIMESTAMP '1970-01-01'), 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created
                FROM public.users WHERE type = 'human' AND lower(email) = lower({email})
                ORDER BY CASE WHEN email = {email} THEN 0 ELSE 1 END, id LIMIT 1")
        .select_one_as().await
}

/// Update a human credential, invalidating the old remember token.
pub(crate) async fn set_password(id: &str, hash: &str) -> laravel::Result<()> {
    db::query!(
        "UPDATE public.users SET password = {hash}, remember_token = NULL,
                updated_at = timezone('UTC', now()) WHERE type = 'human' AND id = {id}"
    )
    .update()
    .await?;
    Ok(())
}

/// Persist a fresh remember token for the framework guard.
pub(crate) async fn set_remember_token(id: &str, token: &str) -> laravel::Result<()> {
    db::query!(
        "UPDATE public.users SET remember_token = {token} WHERE type = 'human' AND id = {id}"
    )
    .update()
    .await?;
    Ok(())
}

/// Create a normalized account inside the caller's transaction.
pub(crate) async fn create_account(
    name: &str,
    email: &str,
    hash: &str,
    verified: bool,
) -> laravel::Result<Account> {
    let id = format!("h{}", laravel::str::ulid());
    db::query!("INSERT INTO public.users (id, name, type, email, password, email_verified_at, created_at, updated_at)
                VALUES ({id}, {name}, 'human', {email}, {hash}, CASE WHEN {verified} THEN timezone('UTC', now()) END,
                timezone('UTC', now()), timezone('UTC', now()))")
        .insert().await?;
    account(&id)
        .await?
        .ok_or_else(|| laravel::Error::msg("Account insert returned no human."))
}

/// Update only the authenticated human. An email change clears verification
/// and the remember token atomically. Returns whether to send verification.
pub(crate) async fn edit_account(
    id: &str,
    name: Option<&str>,
    email: Option<&str>,
) -> laravel::Result<(Account, bool)> {
    db::transaction(async move |_| {
        let old_email = db::query!("SELECT email FROM public.users WHERE type = 'human' AND id = {id} FOR UPDATE")
            .select_one().await?.ok_or_else(|| laravel::abort(401))?
            .try_get::<Option<String>>("email")?;
        let changed = email.is_some() && email != old_email.as_deref();
        db::query!("UPDATE public.users SET name = COALESCE({name}, name), email = COALESCE({email}, email),
                    email_verified_at = CASE WHEN {changed} THEN NULL ELSE email_verified_at END,
                    remember_token = CASE WHEN {changed} THEN NULL ELSE remember_token END,
                    updated_at = timezone('UTC', now()) WHERE type = 'human' AND id = {id}")
            .update().await?;
        if changed && let Some(previous) = old_email.as_deref() {
            remove_reset_token(previous).await?;
        }
        let account = account(id).await?.ok_or_else(|| laravel::abort(401))?;
        Ok((account, changed))
    }).await
}

/// Delete only the confirmed human. Foreign keys keep the deletion atomic.
pub(crate) async fn delete_account(id: &str) -> laravel::Result<()> {
    db::transaction(async move |_| {
        let deleted = db::query!(
            "DELETE FROM public.users WHERE type = 'human' AND id = {id} RETURNING email"
        )
        .delete_returning()
        .await?;
        if let Some(deleted) = deleted
            && let Some(email) = deleted.try_get::<Option<String>>("email")?
        {
            remove_reset_token(&email).await?;
        }
        db::query!("DELETE FROM public.web_sessions WHERE user_id = {id}")
            .delete()
            .await?;
        Ok(())
    })
    .await
}

/// Verify only the address the link signed, even if it changed concurrently.
pub(crate) async fn verify_account(id: &str, email: &str) -> laravel::Result<bool> {
    Ok(db::query!("UPDATE public.users SET email_verified_at = COALESCE(email_verified_at, timezone('UTC', now())),
                   updated_at = timezone('UTC', now()) WHERE type = 'human' AND id = {id} AND email = {email}")
        .update().await? == 1)
}

/// Linked workspace information projected to clients.
#[derive(Clone, Serialize, laravel::db::FromRow)]
pub(crate) struct WorkspaceSummary {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub icon: Option<String>,
    pub color: Option<String>,
}

/// Membership-scoped projection for the account switcher.
pub(crate) async fn memberships(id: &str) -> laravel::Result<Vec<Membership>> {
    db::query!("SELECT w.id::text AS id, w.name, w.slug, w.icon, w.color,
                CASE WHEN w.owner_id = {id} THEN 'owner'
                     WHEN m.role IN ('admin', 'approver', 'member', 'viewer') THEN m.role ELSE 'viewer' END AS role
                FROM public.workspace_members m JOIN public.workspaces w ON w.id = m.workspace_id
                WHERE m.user_id = {id} ORDER BY w.id")
        .select().await?.into_iter().map(|row| Ok(Membership {
            workspace: WorkspaceSummary::from_row(&row)?,
            role: row.try_get("role")?,
        })).collect()
}

/// A human's effective role in their workspace. The fallback can only lower access.
#[derive(Serialize)]
pub(crate) struct Membership {
    pub workspace: WorkspaceSummary,
    pub role: String,
}

/// Default and explicitly selected presentation data for a new workspace.
pub(crate) struct NewWorkspace<'a> {
    pub name: &'a str,
    pub slug: &'a str,
    pub icon: &'a str,
    pub color: &'a str,
}

/// Atomically create the first human and workspace. The same lock order is
/// used by registration, workspace creation, and guest invitation acceptance.
pub(crate) async fn bootstrap(
    name: &str,
    email: &str,
    hash: &str,
    workspace: NewWorkspace<'_>,
) -> laravel::Result<Option<(Account, WorkspaceSummary)>> {
    db::transaction(async move |_| {
        lock_onboarding().await?;
        if !account_flags().await?.0 {
            return Ok(None);
        }
        let owner = create_account(name, email, hash, false).await?;
        let workspace = insert_workspace(&owner.id, workspace).await?;
        Ok(Some((owner, workspace)))
    })
    .await
}

/// Atomically register a human if the installation is still open to signups.
pub(crate) async fn register_account(
    name: &str,
    email: &str,
    hash: &str,
) -> laravel::Result<Option<Account>> {
    db::transaction(async move |_| {
        lock_onboarding().await?;
        if !account_flags().await?.1 {
            return Ok(None);
        }
        create_account(name, email, hash, false).await.map(Some)
    })
    .await
}

/// Prevent a registration from racing past the first workspace insert.
async fn lock_onboarding() -> laravel::Result<()> {
    db::query!("LOCK TABLE public.users, public.workspaces IN SHARE ROW EXCLUSIVE MODE")
        .statement()
        .await?;
    Ok(())
}

/// Create a workspace and its initial records as one transaction.
pub(crate) async fn provision_workspace(
    owner: &str,
    workspace: NewWorkspace<'_>,
) -> laravel::Result<WorkspaceSummary> {
    db::transaction(async move |_| {
        lock_onboarding().await?;
        insert_workspace(owner, workspace).await
    })
    .await
}

/// Bootstrap only the new tenant. Every child uses the freshly inserted UUID
/// (or the ID of its fresh parent). This operation cannot target an existing tenant.
async fn insert_workspace(
    owner: &str,
    input: NewWorkspace<'_>,
) -> laravel::Result<WorkspaceSummary> {
    let NewWorkspace {
        name,
        slug,
        icon,
        color,
    } = input;
    // Match Laravel's time-ordered Workspace IDs. /me returns memberships
    // in this order and the SPA uses the first one for its default landing.
    let id = Uuid::now_v7();
    let workspace = db::query!(
        "INSERT INTO public.workspaces (id, name, slug, icon, color, owner_id, created_at, updated_at)
         VALUES ({id}, {name}, {slug}, {icon}, {color}, {owner}, timezone('UTC', now()), timezone('UTC', now()))
         RETURNING id::text AS id, name, slug, icon, color"
    ).insert_returning_as::<WorkspaceSummary>().await?.ok_or_else(|| laravel::Error::msg("Workspace insert returned no row."))?;
    attach_member(id, owner, "admin").await?;

    let system_id = format!("sys-{}", laravel::str::ulid());
    db::query!("INSERT INTO public.users (id, workspace_id, name, type, agent_type, status, presence, created_at, updated_at)
                VALUES ({system_id}, {id}, 'Automation', 'agent', 'system', 'idle', 'online',
                        timezone('UTC', now()), timezone('UTC', now()))")
        .insert().await?;
    let channel = laravel::str::uuid().to_string();
    db::query!("INSERT INTO public.channels (id, workspace_id, name, type, description, creator_id, created_at, updated_at)
                VALUES ({channel}, {id}, 'general', 'public', 'General discussion and announcements', {owner},
                        timezone('UTC', now()), timezone('UTC', now()))")
        .insert().await?;
    let member = laravel::str::uuid();
    db::query!("INSERT INTO public.channel_members (id, channel_id, user_id, role, joined_at, created_at, updated_at)
                VALUES ({member}, {channel}, {owner}, 'admin', timezone('UTC', now()),
                        timezone('UTC', now()), timezone('UTC', now()))")
        .insert().await?;
    create_shared_document_folder(id, owner).await?;
    record_identity_event(id, "workspace.created", owner, &workspace.id).await?;
    Ok(workspace)
}

/// Give a new tenant the folder its agents may write to by default. People own
/// it from then on: nothing recreates it after somebody deletes it.
async fn create_shared_document_folder(workspace: Uuid, author: &str) -> laravel::Result<()> {
    let folder = laravel::str::uuid().to_string();
    db::query!(
        "WITH folder AS (
            INSERT INTO public.documents
                (id, workspace_id, title, content, author_id, is_folder, created_at, updated_at)
            VALUES ({folder}, {workspace}, 'Shared', '', {author}, true,
                    timezone('UTC', now()), timezone('UTC', now()))
            RETURNING id
         )
         UPDATE public.workspaces SET shared_document_folder_id = (SELECT id FROM folder)
         WHERE id = {workspace}"
    )
    .update()
    .await?;
    Ok(())
}

/// Insert a membership during bootstrap or redemption of a locked invitation.
/// Existing roles survive repeated grants.
async fn attach_member(workspace: Uuid, user: &str, role: &str) -> laravel::Result<bool> {
    let id = laravel::str::uuid();
    Ok(db::query!("INSERT INTO public.workspace_members (id, workspace_id, user_id, role, created_at, updated_at)
                VALUES ({id}, {workspace}, {user}, {role}, timezone('UTC', now()), timezone('UTC', now()))
                ON CONFLICT (workspace_id, user_id) DO NOTHING")
        .insert().await?.rows_affected() == 1)
}

/// Record an internal identity transition in its write transaction. The
/// envelope contains stable IDs only and never includes an email or credential.
async fn record_identity_event(
    workspace: Uuid,
    kind: &str,
    actor: &str,
    subject: &str,
) -> laravel::Result<()> {
    let scope = WorkspaceScope::new(workspace);
    let log = laravel::resolve::<EventLog>().await?;
    let mut envelope = EventEnvelope::new(
        kind.parse()?,
        "identity".parse()?,
        Actor {
            kind: ActorType::Human,
            id: Some(actor.parse()?),
        },
        EventAudience::Internal,
    );
    envelope.subject = Some(subject.to_owned());
    log.append_current(&scope, envelope).await?;
    Ok(())
}

/// Page across the caller's memberships. Keyset predicates keep the tenant
/// join in force in either direction and never use the cursor as authority.
pub(crate) async fn list_workspaces(
    id: &str,
    restricted: Option<Uuid>,
    anchor: Option<Uuid>,
    backward: bool,
    limit: u32,
) -> laravel::Result<Vec<WorkspaceSummary>> {
    let limit = i64::from(limit);
    db::query!(
        "SELECT w.id::text AS id, w.name, w.slug, w.icon, w.color
         FROM public.workspace_members m JOIN public.workspaces w ON w.id = m.workspace_id
         WHERE m.user_id = {id} AND ({restricted}::uuid IS NULL OR w.id = {restricted}) AND (
             {anchor}::uuid IS NULL OR (NOT {backward} AND w.id > {anchor}) OR ({backward} AND w.id < {anchor})
         )
         ORDER BY CASE WHEN {backward} THEN w.id END DESC, CASE WHEN NOT {backward} THEN w.id END ASC
         LIMIT {limit}"
    ).select_as().await
}

/// Read the details of an already authorized workspace root.
pub(crate) async fn workspace_details(
    scope: &super::workspace_scope::WorkspaceScope,
) -> laravel::Result<(WorkspaceSummary, String)> {
    let id = scope.id();
    let row = db::query!("SELECT id::text AS id, name, slug, icon, color,
                         to_char(COALESCE(created_at, TIMESTAMP '1970-01-01'), 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created
                         FROM public.workspaces WHERE id = {id}")
        .select_one().await?.ok_or_else(|| laravel::abort(404))?;
    Ok((WorkspaceSummary::from_row(&row)?, row.try_get("created")?))
}

/// Classify a database uniqueness failure without returning private row details.
pub(crate) fn unique_violation(error: &laravel::Error) -> bool {
    db::is_unique_violation(error)
}

/// Replace a previous password reset token only after the send cooldown.
/// The hash protects both old PHP reset rows and newly issued Rust rows.
pub(crate) async fn save_reset_token(id: &str, email: &str, hash: &str) -> laravel::Result<bool> {
    db::transaction(async move |_| {
        // Lock the account before the broker row. Email changes and deletion
        // take the same lock order so codes cannot outlive an email assignment.
        if db::query!("SELECT id FROM public.users WHERE id = {id} AND type = 'human' AND email = {email} FOR UPDATE")
            .select_one().await?.is_none() {
            return Ok(false);
        }
        Ok(db::query!("INSERT INTO public.password_reset_tokens (email, token, created_at)
            VALUES ({email}, {hash}, timezone('UTC', now()))
            ON CONFLICT (email) DO UPDATE SET token = EXCLUDED.token, created_at = EXCLUDED.created_at
            WHERE public.password_reset_tokens.created_at IS NULL
              OR public.password_reset_tokens.created_at <= timezone('UTC', now()) - INTERVAL '1 minute'")
            .insert().await?.rows_affected() == 1)
    }).await
}

/// Invalidate recovery links when the old address no longer belongs to the account.
async fn remove_reset_token(email: &str) -> laravel::Result<()> {
    db::query!("DELETE FROM public.password_reset_tokens WHERE email = {email}")
        .delete()
        .await?;
    Ok(())
}

/// Atomically consume a live broker token, even when two reset requests race.
/// A stale or wrong token never updates any account.
pub(crate) async fn reset_password(email: &str, token: &str, hash: &str) -> laravel::Result<bool> {
    db::transaction(async move |_| {
        let account = db::query!("SELECT id, email FROM public.users
            WHERE type = 'human' AND lower(email) = lower({email})
            ORDER BY CASE WHEN email = {email} THEN 0 ELSE 1 END, id LIMIT 1 FOR UPDATE")
            .select_one().await?;
        let Some(account) = account else { return Ok(false) };
        let email = account.try_get::<String>("email")?;
        let row = db::query!("SELECT token FROM public.password_reset_tokens
                             WHERE email = {email} AND created_at > timezone('UTC', now()) - INTERVAL '1 hour' FOR UPDATE")
            .select_one().await?;
        let Some(row) = row else { return Ok(false) };
        let expected = row.try_get::<String>("token")?;
        if !laravel::hash::check(token, expected).await {
            return Ok(false);
        }
        let id = account.try_get::<String>("id")?;
        let changed = db::query!("UPDATE public.users SET password = {hash}, remember_token = NULL, updated_at = timezone('UTC', now())
                                  WHERE type = 'human' AND id = {id} AND email = {email}")
            .update().await?;
        if changed != 1 {
            return Ok(false);
        }
        remove_reset_token(&email).await?;
        db::query!("DELETE FROM public.web_sessions WHERE user_id = {id}").delete().await?;
        Ok(true)
    }).await
}

/// Detect relations that prevent deletion without leaking their contents.
pub(crate) fn foreign_key_violation(error: &laravel::Error) -> bool {
    db::is_foreign_key_violation(error)
}

/// Invitation metadata selected only by possession of one live token.
#[derive(Serialize)]
pub(crate) struct Invitation {
    #[serde(skip)]
    id: Uuid,
    pub workspace: WorkspaceSummary,
    inviter: Inviter,
    pub email: String,
    role: String,
    expires_at: String,
}

/// Public inviter identity without private account fields.
#[derive(Serialize)]
struct Inviter {
    id: String,
    name: String,
}

/// The token is the pre-scope credential for reading and accepting an invite.
/// Only active invites are returned. Redemption locks the row before using it.
pub(crate) async fn active_invitation(
    token: &str,
    lock: bool,
) -> laravel::Result<Option<Invitation>> {
    if token.is_empty() || token.len() > 64 {
        return Ok(None);
    }
    // Both branches use the same transaction-bound connection and exact token predicate.
    let row = if lock {
        db::query!("SELECT i.id, i.workspace_id, i.email, i.role, i.inviter_id,
                           to_char(i.created_at + INTERVAL '7 days', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS expires_at
                    FROM public.workspace_invitations i WHERE i.token = {token} AND i.accepted_at IS NULL
                    AND i.created_at > timezone('UTC', now()) - INTERVAL '7 days' FOR UPDATE")
            .select_one().await?
    } else {
        db::query!("SELECT i.id, i.workspace_id, i.email, i.role, i.inviter_id,
                           to_char(i.created_at + INTERVAL '7 days', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS expires_at
                    FROM public.workspace_invitations i WHERE i.token = {token} AND i.accepted_at IS NULL
                    AND i.created_at > timezone('UTC', now()) - INTERVAL '7 days'")
            .select_one().await?
    };
    let Some(row) = row else { return Ok(None) };
    let workspace_id: Uuid = row.try_get("workspace_id")?;
    let inviter_id: String = row.try_get("inviter_id")?;
    let summary = db::query!("SELECT id::text AS id, name, slug, icon, color FROM public.workspaces WHERE id = {workspace_id}")
        .select_one_as().await?.ok_or_else(|| laravel::abort(404))?;
    let inviter = db::query!("SELECT name FROM public.users WHERE id = {inviter_id}")
        .select_one()
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    let role = row.try_get::<String>("role")?;
    let role = match role.as_str() {
        "admin" | "approver" | "member" | "viewer" => role,
        _ => "viewer".to_owned(),
    };
    Ok(Some(Invitation {
        id: row.try_get("id")?,
        workspace: summary,
        inviter: Inviter {
            id: inviter_id,
            name: inviter.try_get("name")?,
        },
        email: row.try_get("email")?,
        role,
        expires_at: row.try_get("expires_at")?,
    }))
}

/// A validated account sign-in or a browser guest's new credentials.
pub(crate) enum Recipient<'a> {
    Member(&'a str),
    Guest { name: &'a str, hash: &'a str },
}

/// Consume an invitation and grant membership atomically. Recheck the
/// account's email under the same lock used for concurrent onboarding.
pub(crate) async fn accept_invitation(
    token: &str,
    recipient: Recipient<'_>,
) -> laravel::Result<(Account, WorkspaceSummary)> {
    db::transaction(async move |_| {
        lock_onboarding().await?;
        let invite = active_invitation(token, true).await?.ok_or_else(|| laravel::abort(404))?;
        let account = match recipient {
            Recipient::Member(id) => {
                let account = account(id).await?.ok_or_else(|| laravel::abort(401))?;
                if !account.email.as_ref().is_some_and(|email| email.to_lowercase() == invite.email.to_lowercase()) {
                    return Err(laravel::abort(403));
                }
                account
            }
            Recipient::Guest { name, hash } => {
                if account_by_email(&invite.email).await?.is_some() {
                    return Err(laravel::abort(409));
                }
                create_account(name, &invite.email.to_lowercase(), hash, true).await?
            }
        };
        let workspace_id = Uuid::parse_str(&invite.workspace.id).map_err(|_| laravel::Error::msg("Invalid stored workspace ID."))?;
        let added = attach_member(workspace_id, &account.id, &invite.role).await?;
        if added {
            record_identity_event(workspace_id, "workspace.member.added", &account.id, &account.id).await?;
        }
        let id = invite.id;
        db::query!("UPDATE public.workspace_invitations SET accepted_at = timezone('UTC', now()), updated_at = timezone('UTC', now()) WHERE id = {id} AND workspace_id = {workspace_id}")
            .update().await?;
        Ok((account, invite.workspace))
    }).await
}

/// Projection for listing or attaching a participant. The query requires a
/// previously authorized scope for both humans and agents.
pub(super) async fn scoped_participants(
    scope: &super::workspace_scope::WorkspaceScope,
    ids: Option<&[String]>,
) -> laravel::Result<Vec<super::workspaces::Participant>> {
    let workspace = scope.id();
    let ids = ids.map(serde_json::to_string).transpose()?;
    db::query!(
        "SELECT u.id, u.name, u.type AS kind, u.avatar, u.agent_type, u.status, u.presence
              FROM public.users u WHERE
              ((u.type = 'agent' AND u.workspace_id = {workspace})
                OR (u.type = 'human' AND EXISTS (SELECT 1 FROM public.workspace_members m
                         WHERE m.workspace_id = {workspace} AND m.user_id = u.id)))
              AND ({ids}::jsonb IS NULL OR jsonb_exists({ids}::jsonb, u.id))
              ORDER BY u.name, u.id"
    )
    .select_as()
    .await
}

/// Return only the agent facts and configured grants in an authorized workspace.
pub(crate) async fn agent_facts(
    scope: &super::workspace_scope::WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<opencompany_authz::facts::Agent>> {
    use opencompany_authz::facts::{Agent, Permission, PermissionRule};

    let workspace = scope.id();
    let row = db::query!(
        "SELECT u.name, u.manager_id FROM public.users u
                        WHERE u.id = {id} AND u.workspace_id = {workspace} AND u.type = 'agent'"
    )
    .select_one()
    .await?;
    let Some(row) = row else { return Ok(None) };
    let grants = db::query!(
        "SELECT p.scope_type, p.scope_key, p.permission, p.requires_approval
        FROM public.agent_permissions p JOIN public.users u ON u.id = p.agent_id
        WHERE u.id = {id} AND u.workspace_id = {workspace} AND u.type = 'agent'
          AND p.scope_type IN ('channel', 'agent')"
    )
    .select()
    .await?;
    let mut facts = Agent {
        name: Some(row.try_get("name")?),
        workspace_id: Some(workspace.to_string()),
        manager_id: row.try_get("manager_id")?,
        channel_grants: None,
        contact_rules: Default::default(),
    };
    for row in grants {
        let kind: String = row.try_get("scope_type")?;
        let key: String = row.try_get("scope_key")?;
        let permission = match row.try_get::<String>("permission")?.as_str() {
            "allow" => Permission::Allow,
            _ => Permission::Deny,
        };
        if kind == "channel" && permission == Permission::Allow {
            facts.channel_grants.get_or_insert_with(Vec::new).push(key);
        } else if kind == "agent" {
            facts.contact_rules.insert(
                key,
                PermissionRule {
                    permission,
                    requires_approval: row.try_get("requires_approval")?,
                },
            );
        }
    }
    Ok(Some(facts))
}

/// Load the root policy facts for a tenant already bound by a trusted server
/// operation, including the same contextual preset used for HTTP requests.
pub(crate) async fn scoped_workspace_policy(
    scope: &super::workspace_scope::WorkspaceScope,
) -> laravel::Result<opencompany_authz::facts::Workspace> {
    use opencompany_authz::{facts::Workspace, policy::Preset};
    let id = scope.id();
    let row = db::query!(
        "SELECT owner_id, governance_preset,
        (SELECT COUNT(*) FROM public.workspace_members m WHERE m.workspace_id = w.id) AS members
        FROM public.workspaces w WHERE w.id = {id}"
    )
    .select_one()
    .await?
    .ok_or_else(|| laravel::abort(404))?;
    let mode: Option<String> = row.try_get("governance_preset")?;
    let preset = match mode.as_deref() {
        Some("personal") => Preset::Personal,
        Some("company") => Preset::Company,
        Some("team") => Preset::Team,
        _ if row.try_get::<i64>("members")? <= 1 => Preset::Personal,
        _ => Preset::Team,
    };
    Ok(Workspace {
        id: id.to_string(),
        owner_id: row.try_get("owner_id")?,
        preset,
    })
}

/// PHP and Rust writers serialize on the same tenant root row. The sequence
/// and predecessor are read and assigned while that lock is held.
pub(crate) async fn append_authorization_entry(
    scope: &super::workspace_scope::WorkspaceScope,
    mut entry: opencompany_authz::ledger::LedgerEntry,
) -> laravel::Result<String> {
    use opencompany_authz::ledger::{EntryKind, entry_hash, redact_details};
    let workspace_id = scope.id();
    if entry.workspace_id != workspace_id.to_string() {
        return Err(laravel::Error::msg(
            "The audit entry belongs to a different workspace.",
        ));
    }
    db::transaction(async move |_| {
        db::query!("SELECT id FROM public.workspaces WHERE id = {workspace_id} FOR NO KEY UPDATE")
            .select_one().await?.ok_or_else(|| laravel::abort(404))?;
        let previous = db::query!("SELECT sequence, entry_hash FROM public.authorization_ledger_entries
                                  WHERE workspace_id = {workspace_id} ORDER BY sequence DESC LIMIT 1")
            .select_one().await?;
        let (sequence, previous_hash) = if let Some(previous) = previous {
            let sequence = previous.try_get::<i64>("sequence")?.checked_add(1)
                .ok_or_else(|| laravel::Error::msg("The audit chain sequence is exhausted."))?;
            (sequence, Some(previous.try_get::<String>("entry_hash")?))
        } else { (1, None) };
        entry.sequence = u64::try_from(sequence)?;
        let timestamp: laravel::time::Timestamp = entry.occurred_at.parse()?;
        // PHP hashes and stores second precision. Truncate first so PostgreSQL's
        // timestamp(0) assignment cannot round to a different hashed instant.
        let occurred_at = laravel::time::Timestamp::from_second(timestamp.as_second())?;
        entry.occurred_at = occurred_at.to_string();
        let hash = entry_hash(&entry, previous_hash.as_deref())?;
        let details = serde_json::to_string(&redact_details(&entry.details))?;
        let trace = entry.trace.as_ref().map(serde_json::to_string).transpose()?;
        let id = laravel::str::ulid().to_string();
        let kind = match entry.kind { EntryKind::Decision => "decision", EntryKind::SecurityChange => "security_change" };
        let opencompany_authz::ledger::LedgerEntry {
            action, effect, reason_code, reason, actor_type, actor_id, on_behalf_of_id,
            resource_type, resource_id, policy_version, policy_hash, correlation_id, run_id, ..
        } = entry;
        let effect = effect.as_str();
        db::query!("INSERT INTO public.authorization_ledger_entries
                    (id, workspace_id, sequence, kind, action, effect, reason_code, reason, actor_type, actor_id,
                     on_behalf_of_id, resource_type, resource_id, policy_version, policy_hash, correlation_id,
                     run_id, details, trace, occurred_at, prev_hash, entry_hash)
                    VALUES ({id}, {workspace_id}, {sequence}, {kind}, {action}, {effect}, {reason_code}, {reason},
                            {actor_type}, {actor_id}, {on_behalf_of_id}, {resource_type}, {resource_id},
                            {policy_version}, {policy_hash}, {correlation_id}, {run_id}, {details}::json,
                            {trace}::json, timezone('UTC', {occurred_at}::timestamptz), {previous_hash}, {hash})")
            .insert().await?;
        Ok(hash)
    }).await
}

/// Resolve exactly one unexpired, unrevoked bearer secret hash.
pub(crate) async fn token_by_digest(hash: &str) -> laravel::Result<Option<TokenRecord>> {
    db::query!("SELECT id, workspace_id, user_id, host_id, kind, scopes::text AS scopes
        FROM public.identity_tokens WHERE secret_hash = {hash} AND revoked_at IS NULL AND expires_at > now()")
        .select_one_as().await
}

/// Persist newly issued credential metadata and its digest, never the secret.
pub(crate) async fn save_token(input: NewToken<'_>) -> laravel::Result<TokenMetadata> {
    let NewToken {
        id,
        workspace,
        user_id,
        host_id,
        name,
        kind,
        hash,
        scopes,
        lifetime_seconds,
    } = input;
    if !(1..=31_536_000).contains(&lifetime_seconds)
        || !(1..=100).contains(&name.trim().chars().count())
    {
        return Err(laravel::abort(422));
    }
    let scopes_json = serde_json::to_string(scopes)?;
    let row = db::query!("INSERT INTO public.identity_tokens
        (id, workspace_id, user_id, host_id, name, kind, secret_hash, scopes, expires_at)
        VALUES ({id}, {workspace}, {user_id}, {host_id}, {name}, {kind}, {hash}, {scopes_json}::jsonb,
                now() + {lifetime_seconds} * INTERVAL '1 second')
        RETURNING to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS expires_at")
        .insert_returning().await?.ok_or_else(|| laravel::Error::msg("Credential insert returned no row."))?;
    Ok(TokenMetadata {
        id,
        name: name.into(),
        scopes: scopes.to_vec(),
        expires_at: row.try_get("expires_at")?,
        revoked_at: None,
    })
}

/// List only the named human's personal tokens from the scoped tenant.
pub(crate) async fn list_personal_tokens(
    scope: &super::workspace_scope::WorkspaceScope,
    user: &str,
) -> laravel::Result<Vec<TokenMetadata>> {
    let workspace = scope.id();
    db::query!("SELECT id, name, scopes::text AS scopes,
                to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS expires_at,
                to_char(revoked_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS revoked_at
         FROM public.identity_tokens WHERE workspace_id = {workspace} AND user_id = {user} AND kind = 'personal'
         ORDER BY created_at DESC, id DESC").select().await?.into_iter().map(|row| Ok(TokenMetadata {
            id: row.try_get("id")?, name: row.try_get("name")?,
            scopes: serde_json::from_str(&row.try_get::<String>("scopes")?)?,
            expires_at: row.try_get("expires_at")?, revoked_at: row.try_get("revoked_at")?,
         })).collect()
}

/// Revoke only a credential owned by this human in the selected workspace.
pub(crate) async fn revoke_personal_token(
    scope: &super::workspace_scope::WorkspaceScope,
    user: &str,
    id: Uuid,
) -> laravel::Result<bool> {
    let workspace = scope.id();
    Ok(db::query!(
        "UPDATE public.identity_tokens SET revoked_at = COALESCE(revoked_at, now())
        WHERE workspace_id = {workspace} AND user_id = {user} AND id = {id} AND kind = 'personal'"
    )
    .update()
    .await?
        == 1)
}

/// End every personal token a departing member holds in the selected workspace.
/// A later invitation then starts without the old credentials.
pub(crate) async fn revoke_member_tokens(
    scope: &WorkspaceScope,
    user: &str,
) -> laravel::Result<()> {
    let workspace = scope.id();
    db::query!(
        "UPDATE public.identity_tokens SET revoked_at = now()
        WHERE workspace_id = {workspace} AND user_id = {user} AND kind = 'personal'
          AND revoked_at IS NULL"
    )
    .update()
    .await?;
    Ok(())
}

/// Swap the live credential for that exact approved host. If insertion fails,
/// rollback preserves the old credential for a retry.
pub(crate) async fn rotate_host_token(
    id: Uuid,
    new: NewToken<'_>,
) -> laravel::Result<TokenMetadata> {
    let workspace = new.workspace;
    let host = new.host_id;
    db::transaction(async move |_| {
        let revoked = db::query!(
            "UPDATE public.identity_tokens SET revoked_at = now()
            WHERE workspace_id = {workspace} AND host_id = {host} AND id = {id} AND kind = 'host'
              AND revoked_at IS NULL AND expires_at > now()"
        )
        .update()
        .await?;
        if revoked != 1 {
            return Err(laravel::abort(401));
        }
        save_token(new).await
    })
    .await
}

/// Recheck that the exact server-side session remains live. Read the stored
/// activity timestamp using Laravel's same configured idle window.
pub(crate) async fn live_session(id: &str, user: &str, idle_seconds: i64) -> laravel::Result<bool> {
    Ok(db::query!(
        "SELECT 1 FROM public.web_sessions WHERE id = {id} AND user_id = {user}
        AND last_activity >= timezone('UTC', now()) - {idle_seconds} * INTERVAL '1 second'"
    )
    .select_one()
    .await?
    .is_some())
}

/// Only persist the user and device code digests, with a bounded lifetime.
pub(crate) async fn save_device_grant(
    workspace: Uuid,
    device_hash: &str,
    user_code_hash: &str,
    scopes: &[String],
) -> laravel::Result<()> {
    let scopes = serde_json::to_string(scopes)?;
    db::query!(
        "INSERT INTO public.identity_device_grants
        (device_hash, user_code_hash, workspace_id, scopes, expires_at, next_poll_at, poll_interval)
        VALUES ({device_hash}, {user_code_hash}, {workspace}, {scopes}::jsonb,
                now() + INTERVAL '10 minutes', now() + INTERVAL '5 seconds', 5)"
    )
    .insert()
    .await?;
    Ok(())
}

/// Approve one live code, preserving any previous authorization. The
/// requested scopes must be a subset of the approving user's capabilities.
pub(crate) async fn approve_device_grant(
    access: &crate::http::auth::AuthorizedWorkspace,
    user: &str,
    hash: &str,
) -> laravel::Result<bool> {
    let workspace = access.scope().id();
    db::transaction(async move |_| {
        let row = db::query!(
            "SELECT scopes::text AS scopes FROM public.identity_device_grants
            WHERE workspace_id = {workspace} AND user_code_hash = {hash}
            AND user_id IS NULL AND denied_at IS NULL AND expires_at > now() FOR UPDATE"
        )
        .select_one()
        .await?;
        let Some(row) = row else { return Ok(false) };
        let scopes = serde_json::from_str::<Vec<String>>(&row.try_get::<String>("scopes")?)?;
        crate::http::auth::tokens::validate_personal_scopes(access, &scopes)?;
        db::query!(
            "UPDATE public.identity_device_grants SET user_id = {user}
                    WHERE workspace_id = {workspace} AND user_code_hash = {hash}"
        )
        .update()
        .await?;
        Ok(true)
    })
    .await
}

/// Keep the denial associated with this code until the device reads it or it expires.
pub(crate) async fn deny_device_grant(scope: &WorkspaceScope, hash: &str) -> laravel::Result<bool> {
    let workspace = scope.id();
    Ok(db::query!(
        "UPDATE public.identity_device_grants SET denied_at = now()
        WHERE workspace_id = {workspace} AND user_code_hash = {hash}
          AND user_id IS NULL AND denied_at IS NULL AND expires_at > now()"
    )
    .update()
    .await?
        == 1)
}

/// Atomically advance polling or consume an approved device authorization.
/// The new personal token only exists if the one-time exchange commits.
pub(crate) async fn exchange_device_grant(
    device_hash: &str,
    secret: String,
    hash: String,
) -> laravel::Result<crate::http::auth::device::DevicePoll> {
    use crate::http::auth::{
        device::{DevicePoll, issue_grant_token},
        tokens::IssuedToken,
    };
    db::transaction(async move |_| {
        let row = db::query!("SELECT workspace_id, user_id, scopes::text AS scopes, denied_at IS NOT NULL AS denied, next_poll_at > now() AS too_fast
            FROM public.identity_device_grants WHERE device_hash = {device_hash} AND expires_at > now() FOR UPDATE")
            .select_one().await?;
        let Some(row) = row else { return Ok(DevicePoll::Expired) };
        if row.try_get::<bool>("denied")? {
            db::query!("DELETE FROM public.identity_device_grants WHERE device_hash = {device_hash}").delete().await?;
            return Ok(DevicePoll::Denied);
        }
        let too_fast = row.try_get::<bool>("too_fast")?;
        let user = row.try_get::<Option<String>>("user_id")?;
        if too_fast || user.is_none() {
            db::query!("UPDATE public.identity_device_grants SET
                poll_interval = LEAST(poll_interval + CASE WHEN {too_fast} THEN 5 ELSE 0 END, 600),
                next_poll_at = now() + LEAST(poll_interval + CASE WHEN {too_fast} THEN 5 ELSE 0 END, 600) * INTERVAL '1 second'
                WHERE device_hash = {device_hash}").update().await?;
            return Ok(if too_fast { DevicePoll::SlowDown } else { DevicePoll::Pending });
        }
        let Some(user) = user else { return Ok(DevicePoll::Pending) };
        let workspace: Uuid = row.try_get("workspace_id")?;
        let scopes = serde_json::from_str::<Vec<String>>(&row.try_get::<String>("scopes")?)?;
        let metadata = issue_grant_token(workspace, &user, &scopes, &hash).await?;
        db::query!("DELETE FROM public.identity_device_grants WHERE device_hash = {device_hash}").delete().await?;
        Ok(DevicePoll::Issued(IssuedToken { metadata, secret }))
    }).await
}

/// Revoke an approved host's live credentials for the workspace kill switch.
pub(crate) async fn revoke_host_tokens(workspace: Uuid, host: Uuid) -> laravel::Result<u64> {
    db::query!("UPDATE public.identity_tokens SET revoked_at = now()
        WHERE workspace_id = {workspace} AND host_id = {host} AND kind = 'host' AND revoked_at IS NULL")
        .update().await
}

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

/// Hold a read lock across document-tree and permission queries.
pub(super) async fn inspect_document_snapshot<T>(
    scope: &WorkspaceScope,
    read: impl AsyncFnOnce() -> laravel::Result<T>,
) -> laravel::Result<T> {
    let id = scope.id();
    db::transaction(async move |tx| {
        db::query!(
            tx,
            "SELECT id FROM public.workspaces WHERE id = {id} FOR SHARE"
        )
        .scalar::<Uuid>()
        .await?
        .ok_or_else(|| laravel::abort(404))?;
        Box::pin(read()).await
    })
    .await
}

/// Resolve folder grants for an actor known to belong to the selected workspace,
/// with the workspace folder that agents may write to by default.
pub(super) async fn document_folder_grants(
    scope: &WorkspaceScope,
    actor: &str,
) -> laravel::Result<opencompany_authz::facts::Context> {
    let workspace = scope.id();
    let rows = db::query!(
        "SELECT p.scope_key, p.permission
        FROM public.agent_permissions p JOIN public.users u ON u.id = p.agent_id
        WHERE u.id = {actor} AND u.workspace_id = {workspace} AND u.type = 'agent'
          AND p.scope_type = 'folder'"
    )
    .select()
    .await?;
    let mut allowed_folders = Vec::new();
    let mut denied_folders = Vec::new();
    for row in rows {
        let key = row.try_get("scope_key")?;
        if row.try_get::<String>("permission")? == "allow" {
            allowed_folders.push(key);
        } else {
            denied_folders.push(key);
        }
    }
    let shared_folder = db::query!(
        "SELECT shared_document_folder_id FROM public.workspaces WHERE id = {workspace}"
    )
    .scalar::<Option<String>>()
    .await?
    .flatten();
    Ok(opencompany_authz::facts::Context::DocumentRuntime {
        allowed_folders,
        denied_folders,
        shared_folder,
    })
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

/// Route a callback to its tenant before a workspace is selected. All three
/// selectors must match the browser that started the still-live attempt.
pub(crate) async fn mcp_callback_target(
    state: &str,
    session: &str,
    actor: &str,
) -> laravel::Result<Option<(Uuid, String)>> {
    let now = laravel::time::Timestamp::now();
    db::query!(
        "SELECT a.workspace_id, c.mcp_server_id FROM public.mcp_oauth_attempts a
         JOIN public.connections c ON c.id = a.connection_id AND c.workspace_id = a.workspace_id
         WHERE a.id = {state} AND a.session_digest = {session} AND a.actor_id = {actor}
           AND a.expires_at > {now} AND c.mcp_server_id IS NOT NULL"
    )
    .select_one()
    .await?
    .map(|row| Ok((row.try_get("workspace_id")?, row.try_get("mcp_server_id")?)))
    .transpose()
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

/// Resolve global human profiles through a fixed workspace membership join.
/// The directional keyset keeps both forward and reverse reads indexable and bounded.
pub(super) async fn directory_people(
    scope: &WorkspaceScope,
    person: Option<&str>,
    cursor: Option<&super::directory_page::DirectoryCursor>,
    limit: u32,
) -> laravel::Result<Vec<super::people::Person>> {
    let workspace = scope.id();
    let edge_name = cursor.map(|edge| edge.name.as_str());
    let edge_id = cursor.map(|edge| edge.id.as_str());
    let forward = cursor.is_none_or(|edge| edge.next);
    let limit = i64::from(limit);
    db::query!(
        "SELECT u.id, u.name, u.email, u.avatar AS avatar_url, u.presence,
                to_char(u.last_seen_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS last_seen_at,
                to_char(COALESCE(u.created_at, TIMESTAMP '1970-01-01'), 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created_at
         FROM public.workspace_members m JOIN public.users u ON u.id = m.user_id
         WHERE m.workspace_id = {workspace} AND u.type = 'human'
           AND ({person}::text IS NULL OR u.id = {person})
           AND ({edge_id}::text IS NULL
                OR ({forward} AND (u.name, u.id) > ({edge_name}, {edge_id}))
                OR (NOT {forward} AND (u.name, u.id) < ({edge_name}, {edge_id})))
         ORDER BY CASE WHEN {forward} THEN u.name END, CASE WHEN {forward} THEN u.id END,
                  CASE WHEN NOT {forward} THEN u.name END DESC, CASE WHEN NOT {forward} THEN u.id END DESC
         LIMIT {limit}"
    ).select_as().await
}

/// Mutate only the caller's human account while their path membership exists.
/// Row locking ensures parallel tabs compare against the latest status.
pub(super) async fn record_heartbeat(
    scope: &WorkspaceScope,
    actor: &str,
    presence: &str,
) -> laravel::Result<Option<bool>> {
    let workspace = scope.id();
    db::query!(
        "WITH prior AS (
            SELECT u.id, u.presence FROM public.users u
            WHERE u.id = {actor} AND u.type = 'human' AND EXISTS (
                SELECT 1 FROM public.workspace_members m WHERE m.user_id = u.id AND m.workspace_id = {workspace}
            ) FOR UPDATE OF u
         )
         UPDATE public.users u SET presence = {presence}, last_seen_at = timezone('UTC', now()),
                                   updated_at = timezone('UTC', now())
         FROM prior WHERE u.id = prior.id RETURNING u.presence IS DISTINCT FROM prior.presence AS changed"
    ).select_one().await?.map(|row| row.try_get("changed")).transpose()
}

/// Other workspaces in which the already-authenticated human has a membership.
/// The publisher refreshes read authority independently for each workspace.
pub(super) async fn presence_workspaces(
    scope: &WorkspaceScope,
    actor: &str,
) -> laravel::Result<Vec<Uuid>> {
    let workspace = scope.id();
    db::query!(
        "SELECT workspace_id FROM public.workspace_members WHERE user_id = {actor} AND workspace_id <> {workspace}"
    ).select().await?.into_iter().map(|row| row.try_get("workspace_id")).collect()
}

/// Convert retained history's foreign-key violation to the v1 conflict status.
pub(super) fn agent_removal_error(error: laravel::Error) -> laravel::Error {
    if db::is_foreign_key_violation(&error) {
        return laravel::abort(409);
    }
    error
}

/// Attach the synthetic teammate to the authorized browser fixture workspace.
pub(crate) async fn seed_directory_member(scope: &WorkspaceScope) -> laravel::Result<()> {
    seed_fixture_member(scope, "Test Teammate", "teammate@example.test", false)
        .await
        .map(|_| ())
}

/// Attach the verified peer used by the browser's direct-message picker.
pub(crate) async fn seed_chat_peer(scope: &WorkspaceScope) -> laravel::Result<String> {
    seed_fixture_member(scope, "Chat Peer", "chat-peer@example.test", true).await
}

/// Insert a passwordless fixture user, then bind their membership in the
/// same transaction. The onboarding lock serializes the email lookup and insert.
async fn seed_fixture_member(
    scope: &WorkspaceScope,
    name: &str,
    email: &str,
    verified: bool,
) -> laravel::Result<String> {
    db::transaction(async move |_| {
        lock_onboarding().await?;
        let member = match account_by_email(email).await? {
            Some(person) => person.id,
            None => {
                let id = Uuid::new_v4().to_string();
                db::query!(
                    "INSERT INTO public.users (id, name, email, type, email_verified_at, created_at, updated_at)
                     VALUES ({id}, {name}, {email}, 'human',
                             CASE WHEN {verified} THEN timezone('UTC', now()) END,
                             timezone('UTC', now()), timezone('UTC', now()))"
                )
                .insert()
                .await?;
                id
            }
        };
        attach_member(scope.id(), &member, "member").await?;
        Ok(member)
    })
    .await
}

/// Find named workspace members and resident agents. Match human email only
/// after restricting the candidate to a member of this authorized workspace.
pub(crate) async fn search_workspace_people(
    scope: &super::workspace_scope::WorkspaceScope,
    term: &str,
    kind: Option<&str>,
) -> laravel::Result<Vec<super::workspaces::Participant>> {
    let workspace = scope.id();
    db::query!(
        "SELECT u.id, u.name, u.type AS kind, u.avatar, u.agent_type, u.status, u.presence
         FROM public.users u
         WHERE ((u.type = 'agent' AND u.workspace_id = {workspace})
              OR (u.type = 'human' AND EXISTS (
                  SELECT 1 FROM public.workspace_members m
                  WHERE m.workspace_id = {workspace} AND m.user_id = u.id)))
           AND ({kind}::varchar IS NULL OR u.type = {kind})
           AND (strpos(lower(u.name), lower({term})) > 0
                OR strpos(lower(u.email), lower({term})) > 0)"
    )
    .select_as()
    .await
}

/// Resolve a repeatable browser fixture membership from the local E2E command.
/// Hold the fixture workspace lock in the caller's transaction.
pub(crate) async fn seed_account_member(
    scope: &WorkspaceScope,
    name: &str,
    email: &str,
    fixture_password: &str,
) -> laravel::Result<()> {
    let account = if let Some(account) = account_by_email(email).await? {
        account
    } else {
        let hash = laravel::hash::make(fixture_password).await?;
        create_account(name, email, hash.as_str(), true).await?
    };
    attach_member(scope.id(), &account.id, "member").await?;
    Ok(())
}

/// Seed the isolated Team workspace with the distinct requester and approver
/// used by the purge browser flow. Only the testing CLI calls this operation.
pub(crate) async fn seed_purge_workspace() -> laravel::Result<(String, String)> {
    const SLUG: &str = "purge-team";
    db::transaction(async |_| {
        lock_onboarding().await?;
        let requester =
            purge_fixture_account("Purge Requester", "purge-requester@example.test").await?;
        let approver =
            purge_fixture_account("Purge Approver", "purge-approver@example.test").await?;
        let workspace = match memberships(&requester.id)
            .await?
            .into_iter()
            .find(|member| member.workspace.slug == SLUG && member.role == "owner")
        {
            Some(member) => member.workspace,
            None => {
                insert_workspace(
                    &requester.id,
                    NewWorkspace {
                        name: "Purge Team",
                        slug: SLUG,
                        icon: "ph:buildings",
                        color: "neutral",
                    },
                )
                .await?
            }
        };
        let id = Uuid::parse_str(&workspace.id)?;
        // Both identities are committed together with the tenant so a retry
        // never sees the fixture as a one-person Personal workspace.
        let owner = &requester.id;
        db::query!(
            "UPDATE public.workspaces SET governance_preset = 'team'
            WHERE id = {id} AND owner_id = {owner}"
        )
        .update()
        .await?;
        attach_member(id, &approver.id, "approver").await?;
        Ok((requester.id, workspace.id))
    })
    .await
}

/// Return the verified synthetic login guarded by the caller's onboarding lock.
async fn purge_fixture_account(name: &str, email: &str) -> laravel::Result<Account> {
    if let Some(account) = account_by_email(email).await? {
        return Ok(account);
    }
    let hash = laravel::hash::make("Fixture-password-2026").await?;
    create_account(name, email, hash.as_str(), true).await
}

/// List live framework sessions owned by the authenticated human. The raw
/// session identifier is compared inside PostgreSQL and never returned.
pub(crate) async fn active_account_sessions(
    user: &str,
    session: &str,
    idle_seconds: i64,
) -> laravel::Result<Vec<super::account::sessions::SessionDevice>> {
    db::query!(
        "SELECT encode(sha256(convert_to(id, 'UTF8')), 'hex') AS id,
                id = {session} AS current, ip_address, user_agent,
                to_char(last_activity, 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS last_activity_at
         FROM public.web_sessions WHERE user_id = {user}
            AND last_activity >= timezone('UTC', now()) - {idle_seconds} * INTERVAL '1 second'"
    )
    .select_as()
    .await
}

/// Remove one live session and invalidate persistent remember credentials.
/// The default Laravel store only updates sessions it previously loaded, so
/// an in-flight request using the deleted session cannot insert it again.
pub(crate) async fn revoke_account_session(
    user: &str,
    selector: &str,
    session: &str,
    idle_seconds: i64,
) -> laravel::Result<Option<bool>> {
    db::transaction(async move |_| {
        let deleted = db::query!(
            "DELETE FROM public.web_sessions
             WHERE user_id = {user} AND encode(sha256(convert_to(id, 'UTF8')), 'hex') = {selector}
                AND last_activity >= timezone('UTC', now()) - {idle_seconds} * INTERVAL '1 second'
             RETURNING id = {session} AS current"
        )
        .scalar::<bool>()
        .await?;
        if deleted.is_some() {
            db::query!(
                "UPDATE public.users SET remember_token = NULL WHERE id = {user} AND type = 'human'"
            )
            .update()
            .await?;
        }
        Ok(deleted)
    })
    .await
}

/// Seed the same installation-wide Telegram identity as the PHP browser suite.
/// The caller runs only against the fixture database.
pub(crate) async fn seed_telegram_identity(user: &str) -> laravel::Result<()> {
    let id = Uuid::new_v4().to_string();
    db::query!(
        "INSERT INTO public.user_external_identities (id, provider, external_id, user_id)
         VALUES ({id}, 'telegram', '7742', {user}) ON CONFLICT (provider, external_id) DO NOTHING"
    )
    .insert()
    .await?;
    Ok(())
}

/// Resolve a public calendar capability without exposing any other subscriptions.
pub(super) async fn calendar_feed_subject(token: &str) -> laravel::Result<Option<(Uuid, Uuid)>> {
    let Some(row) =
        db::query!("SELECT workspace_id, id FROM public.calendar_feeds WHERE token = {token}")
            .select_one()
            .await?
    else {
        return Ok(None);
    };
    Ok(Some((row.try_get("workspace_id")?, row.try_get("id")?)))
}

/// Read only participant data needed by the ICS writer after scoped event resolution.
pub(super) async fn calendar_participant_email(
    scope: &super::workspace_scope::WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<String>> {
    let workspace = scope.id();
    let Some(row) = db::query!(
        "SELECT u.email FROM public.users u WHERE u.id = {id} AND (
            (u.type = 'agent' AND u.workspace_id = {workspace}) OR
            (u.type = 'human' AND EXISTS (SELECT 1 FROM public.workspace_members m
                WHERE m.workspace_id = {workspace} AND m.user_id = u.id)))"
    )
    .select_one()
    .await?
    else {
        return Ok(None);
    };
    row.try_get("email")
}

/// Sum only one workspace's object-backed bytes. A file's current object
/// also has a version row, so count the row only once. Old inline versions
/// may live in the database, but do not consume object storage quota.
pub(super) async fn file_storage_bytes(scope: &WorkspaceScope) -> laravel::Result<i64> {
    let workspace = scope.id();
    let row = db::query!(
        "SELECT LEAST(9223372036854775807::numeric,
            COALESCE((SELECT sum(GREATEST(f.size, 0)) FROM public.workspace_files f
                       WHERE f.workspace_id = {workspace}), 0)
          + COALESCE((SELECT sum(GREATEST(v.size, 0)) FROM public.workspace_file_versions v
                       JOIN public.workspace_files f ON f.id = v.workspace_file_id AND f.workspace_id = v.workspace_id
                      WHERE v.workspace_id = {workspace} AND v.encoding = 'storage'
                        AND v.content IS DISTINCT FROM f.storage_path), 0))::bigint AS used"
    ).select_one().await?.ok_or_else(|| laravel::Error::msg("Missing file storage byte total."))?;
    row.try_get("used")
}

/// Installation maintenance scans only expired trash IDs. The domain rechecks
/// the age and preset under the workspace's mutation lock before claiming.
pub(super) async fn expired_files(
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
pub(super) async fn prune_api_replays(cutoff: laravel::time::Timestamp) -> laravel::Result<()> {
    db::query!("DELETE FROM public.api_request_replays WHERE expires_at <= {cutoff}")
        .statement()
        .await?;
    Ok(())
}

/// Read a receipt of the former PHP application by a digest of its fully scoped request.
/// Avok's native replay transaction serializes retries before this lookup.
pub(crate) async fn legacy_work_receipt(
    scope_hash: &str,
) -> laravel::Result<Option<(i16, String, String)>> {
    let receipt = db::query!(
        "SELECT status, payload_hash, body FROM public.work_request_replays
         WHERE scope_hash = {scope_hash} AND NOT encrypted_body AND expires_at > CURRENT_TIMESTAMP"
    )
    .select_one()
    .await?;
    receipt
        .map(|row| {
            Ok((
                row.try_get("status")?,
                row.try_get("payload_hash")?,
                row.try_get("body")?,
            ))
        })
        .transpose()
}

/// Installation Codex tokens are shared across workspaces by the PHP contract.
/// Hold a single lock across refresh, replacement and disconnect so stale
/// network responses cannot restore a retired credential.
pub(crate) async fn codex_transition<T: Send>(
    operation: impl AsyncFnOnce() -> laravel::Result<T> + Send,
) -> laravel::Result<T> {
    db::transaction(async move |tx| {
        tx.query("SELECT pg_advisory_xact_lock(hashtextextended('opencompany:codex-token', 0))")
            .statement()
            .await?;
        Box::pin(operation()).await
    })
    .await
}

/// Return the installation's latest token record in the legacy shape.
pub(crate) async fn codex_token() -> laravel::Result<Option<super::integrations::codex::CodexToken>>
{
    db::query!("SELECT id, access_token, refresh_token, expires_at, account_id, email, token_data, updated_at
        FROM public.codex_tokens ORDER BY created_at DESC NULLS LAST, id DESC LIMIT 1")
        .select_one_as().await
}

/// Save encrypted credentials while holding the installation token lock.
pub(crate) async fn save_codex_token(
    row: super::integrations::codex::CodexToken,
) -> laravel::Result<()> {
    let super::integrations::codex::CodexToken {
        id,
        access_token,
        refresh_token,
        expires_at,
        account_id,
        email,
        token_data,
        ..
    } = row;
    if id == 0 {
        db::query!("INSERT INTO public.codex_tokens
            (access_token, refresh_token, expires_at, account_id, email, token_data, created_at, updated_at)
            VALUES ({access_token}, {refresh_token}, {expires_at}, {account_id}, {email}, {token_data}, now(), now())")
            .insert().await?;
    } else {
        db::query!("UPDATE public.codex_tokens SET access_token = {access_token}, refresh_token = {refresh_token},
            expires_at = {expires_at}, account_id = {account_id}, email = {email}, token_data = {token_data},
            updated_at = now() WHERE id = {id}")
            .statement().await?;
    }
    Ok(())
}

/// Clear the installation token store under the same lock as refresh.
pub(crate) async fn clear_codex_token() -> laravel::Result<()> {
    codex_transition(async || {
        db::query!("DELETE FROM public.codex_tokens")
            .statement()
            .await?;
        Ok(())
    })
    .await
}

/// Resolve a presented gateway bearer digest to its workspace and ID before
/// the caller can obtain a scope. No other key metadata crosses this lookup.
pub(crate) async fn gateway_key_scope(
    hash: &str,
) -> laravel::Result<Option<(WorkspaceScope, Uuid)>> {
    let row = db::query!(
        "SELECT workspace_id, id FROM public.ai_gateway_api_keys WHERE key_hash = {hash}"
    )
    .select_one()
    .await?;
    row.map(|row| {
        Ok((
            WorkspaceScope::new(row.try_get("workspace_id")?),
            row.try_get("id")?,
        ))
    })
    .transpose()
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

/// Resolve credential candidates at ingress before any workspace is known.
/// The caller verifies the exact provider proof and discards ambiguous matches
/// before constructing a scope. This projection never leaves the server.
pub(crate) async fn telegram_connections() -> laravel::Result<Vec<super::telegram::Setting>> {
    db::query!(
        "SELECT id, workspace_id, integration_id, config, enabled, is_default, account_alias
        FROM public.integration_settings WHERE integration_id = 'telegram' AND enabled
        ORDER BY is_default DESC, id"
    )
    .select_as()
    .await
}

/// Return only the installation identity matching a verified Telegram sender.
/// The caller still checks current human membership in the selected workspace.
pub(crate) async fn telegram_identity(external_id: &str) -> laravel::Result<Option<String>> {
    let row = db::query!(
        "SELECT user_id FROM public.user_external_identities
        WHERE provider = 'telegram' AND external_id = {external_id}"
    )
    .select_one()
    .await?;
    row.map(|row| row.try_get("user_id")).transpose()
}

/// Bind a verified external identity once. The existing unique provider key
/// arbitrates cross-workspace races, and an existing owner cannot be replaced.
pub(crate) async fn link_telegram_identity(
    actor: &str,
    external_id: &str,
    display_name: Option<&str>,
) -> laravel::Result<bool> {
    let id = Uuid::new_v4().to_string();
    db::query!("INSERT INTO public.user_external_identities
        (id, user_id, provider, external_id, display_name, created_at, updated_at)
        VALUES ({id}, {actor}, 'telegram', {external_id}, {display_name}, timezone('UTC', now()), timezone('UTC', now()))
        ON CONFLICT (provider, external_id) DO NOTHING")
        .insert().await?;
    Ok(telegram_identity(external_id).await?.as_deref() == Some(actor))
}

/// Project workspace display metadata after membership and the Telegram proof
/// have both been validated. This query cannot enumerate tenants.
pub(crate) async fn telegram_workspace_label(
    scope: &WorkspaceScope,
) -> laravel::Result<(String, String)> {
    let id = scope.id();
    let row = db::query!("SELECT name, slug FROM public.workspaces WHERE id = {id}")
        .select_one()
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    Ok((row.try_get("name")?, row.try_get("slug")?))
}

/// Resolve a linked person's display label after launch authentication.
pub(crate) async fn telegram_display_name(
    external_id: &str,
    actor: &str,
) -> laravel::Result<Option<String>> {
    let row = db::query!(
        "SELECT display_name FROM public.user_external_identities
        WHERE provider = 'telegram' AND external_id = {external_id} AND user_id = {actor}"
    )
    .select_one()
    .await?;
    Ok(row
        .map(|row| row.try_get("display_name"))
        .transpose()?
        .flatten())
}

/// Resolve already linked Telegram IDs of the authenticated human for a
/// scoped private test delivery. The caller still checks a known bot lane.
pub(crate) async fn telegram_external_ids(actor: &str) -> laravel::Result<Vec<String>> {
    let rows = db::query!(
        "SELECT external_id FROM public.user_external_identities
        WHERE provider = 'telegram' AND user_id = {actor} ORDER BY created_at DESC, id LIMIT 20"
    )
    .select()
    .await?;
    rows.into_iter()
        .map(|row| row.try_get("external_id"))
        .collect()
}
