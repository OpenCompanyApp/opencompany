//! Human accounts, password recovery and signed-in sessions.

use laravel::db;

use crate::models::user::Account;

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
    Ok((row.try_get("setup_required")?, row.try_get("registration_open")?))
}

/// Load one human account by the installation-wide authenticated ID.
pub(crate) async fn account(id: &str) -> laravel::Result<Option<Account>> {
    db::query!(
        "SELECT id, name, email, avatar, password, remember_token,
                to_char(email_verified_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS verified,
                to_char(COALESCE(created_at, TIMESTAMP '1970-01-01'), 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created
                FROM public.users WHERE type = 'human' AND id = {id}"
    )
    .select_one_as()
    .await
}

/// Login and invitation discovery may look up a human by normalized email.
pub(crate) async fn account_by_email(email: &str) -> laravel::Result<Option<Account>> {
    db::query!(
        "SELECT id, name, email, avatar, password, remember_token,
                to_char(email_verified_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS verified,
                to_char(COALESCE(created_at, TIMESTAMP '1970-01-01'), 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created
                FROM public.users WHERE type = 'human' AND lower(email) = lower({email})
                ORDER BY CASE WHEN email = {email} THEN 0 ELSE 1 END, id LIMIT 1"
    )
    .select_one_as()
    .await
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
    db::query!("UPDATE public.users SET remember_token = {token} WHERE type = 'human' AND id = {id}")
        .update()
        .await?;
    Ok(())
}

/// Create a normalized account inside the caller's transaction.
pub(crate) async fn create_account(name: &str, email: &str, hash: &str, verified: bool) -> laravel::Result<Account> {
    let id = format!("h{}", laravel::str::ulid());
    db::query!(
        "INSERT INTO public.users (id, name, type, email, password, email_verified_at, created_at, updated_at)
                VALUES ({id}, {name}, 'human', {email}, {hash}, CASE WHEN {verified} THEN timezone('UTC', now()) END,
                timezone('UTC', now()), timezone('UTC', now()))"
    )
    .insert()
    .await?;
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
            .select_one()
            .await?
            .ok_or_else(|| laravel::abort(401))?
            .try_get::<Option<String>>("email")?;
        let changed = email.is_some() && email != old_email.as_deref();
        db::query!(
            "UPDATE public.users SET name = COALESCE({name}, name), email = COALESCE({email}, email),
                    email_verified_at = CASE WHEN {changed} THEN NULL ELSE email_verified_at END,
                    remember_token = CASE WHEN {changed} THEN NULL ELSE remember_token END,
                    updated_at = timezone('UTC', now()) WHERE type = 'human' AND id = {id}"
        )
        .update()
        .await?;
        if changed && let Some(previous) = old_email.as_deref() {
            remove_reset_token(previous).await?;
        }
        let account = account(id).await?.ok_or_else(|| laravel::abort(401))?;
        Ok((account, changed))
    })
    .await
}

/// Delete only the confirmed human. Foreign keys keep the deletion atomic.
pub(crate) async fn delete_account(id: &str) -> laravel::Result<()> {
    db::transaction(async move |_| {
        let deleted = db::query!("DELETE FROM public.users WHERE type = 'human' AND id = {id} RETURNING email")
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
    Ok(db::query!(
        "UPDATE public.users SET email_verified_at = COALESCE(email_verified_at, timezone('UTC', now())),
                   updated_at = timezone('UTC', now()) WHERE type = 'human' AND id = {id} AND email = {email}"
    )
    .update()
    .await?
        == 1)
}

/// Atomically register a human if the installation is still open to signups.
pub(crate) async fn register_account(name: &str, email: &str, hash: &str) -> laravel::Result<Option<Account>> {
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
pub(super) async fn lock_onboarding() -> laravel::Result<()> {
    db::query!("LOCK TABLE public.users, public.workspaces IN SHARE ROW EXCLUSIVE MODE")
        .statement()
        .await?;
    Ok(())
}

/// Replace a previous password reset token only after the send cooldown.
/// The hash protects both old PHP reset rows and newly issued Rust rows.
pub(crate) async fn save_reset_token(id: &str, email: &str, hash: &str) -> laravel::Result<bool> {
    db::transaction(async move |_| {
        // Lock the account before the broker row. Email changes and deletion
        // take the same lock order so codes cannot outlive an email assignment.
        if db::query!("SELECT id FROM public.users WHERE id = {id} AND type = 'human' AND email = {email} FOR UPDATE")
            .select_one()
            .await?
            .is_none()
        {
            return Ok(false);
        }
        Ok(db::query!(
            "INSERT INTO public.password_reset_tokens (email, token, created_at)
            VALUES ({email}, {hash}, timezone('UTC', now()))
            ON CONFLICT (email) DO UPDATE SET token = EXCLUDED.token, created_at = EXCLUDED.created_at
            WHERE public.password_reset_tokens.created_at IS NULL
              OR public.password_reset_tokens.created_at <= timezone('UTC', now()) - INTERVAL '1 minute'"
        )
        .insert()
        .await?
        .rows_affected()
            == 1)
    })
    .await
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

/// List live framework sessions owned by the authenticated human. The raw
/// session identifier is compared inside PostgreSQL and never returned.
pub(crate) async fn active_account_sessions(
    user: &str,
    session: &str,
    idle_seconds: i64,
) -> laravel::Result<Vec<crate::models::account::sessions::SessionDevice>> {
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
            db::query!("UPDATE public.users SET remember_token = NULL WHERE id = {user} AND type = 'human'")
                .update()
                .await?;
        }
        Ok(deleted)
    })
    .await
}
