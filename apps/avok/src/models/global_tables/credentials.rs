//! API tokens, device approvals, gateway keys and the installation's Codex login.

use laravel::{db, str::Uuid};

use crate::{
    http::auth::tokens::{NewToken, TokenMetadata, TokenRecord},
    models::workspace_scope::WorkspaceScope,
};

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
    scope: &WorkspaceScope,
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
    scope: &WorkspaceScope,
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
pub(crate) async fn codex_token()
-> laravel::Result<Option<crate::models::integrations::codex::CodexToken>> {
    db::query!("SELECT id, access_token, refresh_token, expires_at, account_id, email, token_data, updated_at
        FROM public.codex_tokens ORDER BY created_at DESC NULLS LAST, id DESC LIMIT 1")
        .select_one_as().await
}

/// Save encrypted credentials while holding the installation token lock.
pub(crate) async fn save_codex_token(
    row: crate::models::integrations::codex::CodexToken,
) -> laravel::Result<()> {
    let crate::models::integrations::codex::CodexToken {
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
