//! Workspace creation, membership, and the policy and audit rows of a tenant root.

use laravel::{
    db::{self, FromRow},
    str::Uuid,
};
use serde::Serialize;

use super::{account_flags, create_account, lock_onboarding};
use crate::{
    domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog},
    models::{user::Account, workspace_scope::WorkspaceScope},
};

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
    db::query!(
        "SELECT w.id::text AS id, w.name, w.slug, w.icon, w.color,
                CASE WHEN w.owner_id = {id} THEN 'owner'
                     WHEN m.role IN ('admin', 'approver', 'member', 'viewer') THEN m.role ELSE 'viewer' END AS role
                FROM public.workspace_members m JOIN public.workspaces w ON w.id = m.workspace_id
                WHERE m.user_id = {id} ORDER BY w.id"
    )
    .select()
    .await?
    .into_iter()
    .map(|row| {
        Ok(Membership {
            workspace: WorkspaceSummary::from_row(&row)?,
            role: row.try_get("role")?,
        })
    })
    .collect()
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

/// Create a workspace and its initial records as one transaction.
pub(crate) async fn provision_workspace(owner: &str, workspace: NewWorkspace<'_>) -> laravel::Result<WorkspaceSummary> {
    db::transaction(async move |_| {
        lock_onboarding().await?;
        insert_workspace(owner, workspace).await
    })
    .await
}

/// Bootstrap only the new tenant. Every child uses the freshly inserted UUID
/// (or the ID of its fresh parent). This operation cannot target an existing tenant.
pub(super) async fn insert_workspace(owner: &str, input: NewWorkspace<'_>) -> laravel::Result<WorkspaceSummary> {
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
    )
    .insert_returning_as::<WorkspaceSummary>()
    .await?
    .ok_or_else(|| laravel::Error::msg("Workspace insert returned no row."))?;
    attach_member(id, owner, "admin").await?;

    let system_id = format!("sys-{}", laravel::str::ulid());
    db::query!(
        "INSERT INTO public.users (id, workspace_id, name, type, agent_type, status, presence, created_at, updated_at)
                VALUES ({system_id}, {id}, 'Automation', 'agent', 'system', 'idle', 'online',
                        timezone('UTC', now()), timezone('UTC', now()))"
    )
    .insert()
    .await?;
    let channel = laravel::str::uuid().to_string();
    db::query!(
        "INSERT INTO public.channels (id, workspace_id, name, type, description, creator_id, created_at, updated_at)
                VALUES ({channel}, {id}, 'general', 'public', 'General discussion and announcements', {owner},
                        timezone('UTC', now()), timezone('UTC', now()))"
    )
    .insert()
    .await?;
    let member = laravel::str::uuid();
    db::query!(
        "INSERT INTO public.channel_members (id, channel_id, user_id, role, joined_at, created_at, updated_at)
                VALUES ({member}, {channel}, {owner}, 'admin', timezone('UTC', now()),
                        timezone('UTC', now()), timezone('UTC', now()))"
    )
    .insert()
    .await?;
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
pub(super) async fn attach_member(workspace: Uuid, user: &str, role: &str) -> laravel::Result<bool> {
    let id = laravel::str::uuid();
    Ok(db::query!(
        "INSERT INTO public.workspace_members (id, workspace_id, user_id, role, created_at, updated_at)
                VALUES ({id}, {workspace}, {user}, {role}, timezone('UTC', now()), timezone('UTC', now()))
                ON CONFLICT (workspace_id, user_id) DO NOTHING"
    )
    .insert()
    .await?
    .rows_affected()
        == 1)
}

/// Record an internal identity transition in its write transaction. The
/// envelope contains stable IDs only and never includes an email or credential.
pub(super) async fn record_identity_event(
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
    )
    .select_as()
    .await
}

/// Read the details of an already authorized workspace root.
pub(crate) async fn workspace_details(scope: &WorkspaceScope) -> laravel::Result<(WorkspaceSummary, String)> {
    let id = scope.id();
    let row = db::query!("SELECT id::text AS id, name, slug, icon, color,
                         to_char(COALESCE(created_at, TIMESTAMP '1970-01-01'), 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created
                         FROM public.workspaces WHERE id = {id}")
        .select_one().await?.ok_or_else(|| laravel::abort(404))?;
    Ok((WorkspaceSummary::from_row(&row)?, row.try_get("created")?))
}

/// Load the root policy facts for a tenant already bound by a trusted server
/// operation, including the same contextual preset used for HTTP requests.
pub(crate) async fn scoped_workspace_policy(
    scope: &WorkspaceScope,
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
    scope: &WorkspaceScope,
    mut entry: opencompany_authz::ledger::LedgerEntry,
) -> laravel::Result<String> {
    use opencompany_authz::ledger::{EntryKind, entry_hash, redact_details};
    let workspace_id = scope.id();
    if entry.workspace_id != workspace_id.to_string() {
        return Err(laravel::Error::msg("The audit entry belongs to a different workspace."));
    }
    db::transaction(async move |_| {
        db::query!("SELECT id FROM public.workspaces WHERE id = {workspace_id} FOR NO KEY UPDATE")
            .select_one()
            .await?
            .ok_or_else(|| laravel::abort(404))?;
        let previous = db::query!(
            "SELECT sequence, entry_hash FROM public.authorization_ledger_entries
                                  WHERE workspace_id = {workspace_id} ORDER BY sequence DESC LIMIT 1"
        )
        .select_one()
        .await?;
        let (sequence, previous_hash) = if let Some(previous) = previous {
            let sequence = previous
                .try_get::<i64>("sequence")?
                .checked_add(1)
                .ok_or_else(|| laravel::Error::msg("The audit chain sequence is exhausted."))?;
            (sequence, Some(previous.try_get::<String>("entry_hash")?))
        } else {
            (1, None)
        };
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
        let kind = match entry.kind {
            EntryKind::Decision => "decision",
            EntryKind::SecurityChange => "security_change",
        };
        let opencompany_authz::ledger::LedgerEntry {
            action,
            effect,
            reason_code,
            reason,
            actor_type,
            actor_id,
            on_behalf_of_id,
            resource_type,
            resource_id,
            policy_version,
            policy_hash,
            correlation_id,
            run_id,
            ..
        } = entry;
        let effect = effect.as_str();
        db::query!(
            "INSERT INTO public.authorization_ledger_entries
                    (id, workspace_id, sequence, kind, action, effect, reason_code, reason, actor_type, actor_id,
                     on_behalf_of_id, resource_type, resource_id, policy_version, policy_hash, correlation_id,
                     run_id, details, trace, occurred_at, prev_hash, entry_hash)
                    VALUES ({id}, {workspace_id}, {sequence}, {kind}, {action}, {effect}, {reason_code}, {reason},
                            {actor_type}, {actor_id}, {on_behalf_of_id}, {resource_type}, {resource_id},
                            {policy_version}, {policy_hash}, {correlation_id}, {run_id}, {details}::json,
                            {trace}::json, timezone('UTC', {occurred_at}::timestamptz), {previous_hash}, {hash})"
        )
        .insert()
        .await?;
        Ok(hash)
    })
    .await
}
