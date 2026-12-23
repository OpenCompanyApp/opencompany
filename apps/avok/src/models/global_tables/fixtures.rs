//! Synthetic people and workspaces for the browser tests.

use laravel::{db, str::Uuid};

use super::{
    NewWorkspace, account_by_email, attach_member, create_account, insert_workspace,
    lock_onboarding, memberships,
};
use crate::models::{user::Account, workspace_scope::WorkspaceScope};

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
