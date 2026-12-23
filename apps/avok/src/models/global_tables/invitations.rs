//! Invitations, read and accepted with the token as the only credential.

use laravel::{db, str::Uuid};
use serde::Serialize;

use super::{
    WorkspaceSummary, account, account_by_email, attach_member, create_account, lock_onboarding, record_identity_event,
};
use crate::models::user::Account;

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
pub(crate) async fn active_invitation(token: &str, lock: bool) -> laravel::Result<Option<Invitation>> {
    if token.is_empty() || token.len() > 64 {
        return Ok(None);
    }
    // Both branches use the same transaction-bound connection and exact token predicate.
    let row = if lock {
        db::query!(
            "SELECT i.id, i.workspace_id, i.email, i.role, i.inviter_id,
                           to_char(i.created_at + INTERVAL '7 days', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS expires_at
                    FROM public.workspace_invitations i WHERE i.token = {token} AND i.accepted_at IS NULL
                    AND i.created_at > timezone('UTC', now()) - INTERVAL '7 days' FOR UPDATE"
        )
        .select_one()
        .await?
    } else {
        db::query!(
            "SELECT i.id, i.workspace_id, i.email, i.role, i.inviter_id,
                           to_char(i.created_at + INTERVAL '7 days', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS expires_at
                    FROM public.workspace_invitations i WHERE i.token = {token} AND i.accepted_at IS NULL
                    AND i.created_at > timezone('UTC', now()) - INTERVAL '7 days'"
        )
        .select_one()
        .await?
    };
    let Some(row) = row else { return Ok(None) };
    let workspace_id: Uuid = row.try_get("workspace_id")?;
    let inviter_id: String = row.try_get("inviter_id")?;
    let summary =
        db::query!("SELECT id::text AS id, name, slug, icon, color FROM public.workspaces WHERE id = {workspace_id}")
            .select_one_as()
            .await?
            .ok_or_else(|| laravel::abort(404))?;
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
