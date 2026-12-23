//! API tokens, device approvals, gateway keys and the installation's Codex login.

use laravel::{db, str::Uuid};

use crate::{
    http::auth::{
        device::{ApprovedDevice, DevicePoll, IssuedDevice, PendingDevice, issue_grant_token},
        tokens::{IssuedToken, NewToken, TokenMetadata, TokenRecord},
    },
    models::workspace_scope::WorkspaceScope,
};

/// Resolve exactly one unexpired, unrevoked bearer secret hash.
pub(crate) async fn token_by_digest(hash: &str) -> laravel::Result<Option<TokenRecord>> {
    db::query!(
        "SELECT id, workspace_id, user_id, host_id, kind, scopes::text AS scopes
        FROM public.identity_tokens WHERE secret_hash = {hash} AND revoked_at IS NULL AND expires_at > now()"
    )
    .select_one_as()
    .await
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
    if !(1..=31_536_000).contains(&lifetime_seconds) || !(1..=100).contains(&name.trim().chars().count()) {
        return Err(laravel::abort(422));
    }
    let scopes_json = serde_json::to_string(scopes)?;
    let row = db::query!(
        "INSERT INTO public.identity_tokens
        (id, workspace_id, user_id, host_id, name, kind, secret_hash, scopes, expires_at)
        VALUES ({id}, {workspace}, {user_id}, {host_id}, {name}, {kind}, {hash}, {scopes_json}::jsonb,
                now() + {lifetime_seconds} * INTERVAL '1 second')
        RETURNING to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS expires_at"
    )
    .insert_returning()
    .await?
    .ok_or_else(|| laravel::Error::msg("Credential insert returned no row."))?;
    Ok(TokenMetadata {
        id,
        name: name.into(),
        scopes: scopes.to_vec(),
        expires_at: row.try_get("expires_at")?,
        revoked_at: None,
    })
}

/// List only the named human's personal tokens from the scoped tenant.
pub(crate) async fn list_personal_tokens(scope: &WorkspaceScope, user: &str) -> laravel::Result<Vec<TokenMetadata>> {
    let workspace = scope.id();
    db::query!(
        "SELECT id, name, scopes::text AS scopes,
                to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS expires_at,
                to_char(revoked_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS revoked_at
         FROM public.identity_tokens WHERE workspace_id = {workspace} AND user_id = {user} AND kind = 'personal'
         ORDER BY created_at DESC, id DESC"
    )
    .select()
    .await?
    .into_iter()
    .map(|row| {
        Ok(TokenMetadata {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            scopes: serde_json::from_str(&row.try_get::<String>("scopes")?)?,
            expires_at: row.try_get("expires_at")?,
            revoked_at: row.try_get("revoked_at")?,
        })
    })
    .collect()
}

/// Revoke only a credential owned by this human in the selected workspace.
pub(crate) async fn revoke_personal_token(scope: &WorkspaceScope, user: &str, id: Uuid) -> laravel::Result<bool> {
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
pub(crate) async fn revoke_member_tokens(scope: &WorkspaceScope, user: &str) -> laravel::Result<()> {
    let workspace = scope.id();
    // Refuse the devices they approved that did not collect a token yet. This
    // goes first: it waits for an exchange in progress, and the next query then
    // sees the token of that exchange.
    db::query!(
        "UPDATE public.identity_device_grants
        SET workspace_id = NULL, user_id = NULL, denied_at = now()
        WHERE workspace_id = {workspace} AND user_id = {user}"
    )
    .update()
    .await?;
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
pub(crate) async fn rotate_host_token(id: Uuid, new: NewToken<'_>) -> laravel::Result<TokenMetadata> {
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

/// A device sign-in to store. It has no workspace until a person approves it.
pub(crate) struct NewDeviceGrant<'a> {
    pub id: Uuid,
    pub device_hash: &'a str,
    pub user_code_hash: &'a str,
    pub device_name: &'a str,
    pub scopes: &'a [String],
    pub lifetime_seconds: i64,
    pub poll_interval: i32,
}

/// Persist the digests of both codes with a bounded lifetime, never the codes
/// themselves. Expired grants of any device are cleared on the way.
pub(crate) async fn save_device_grant(grant: NewDeviceGrant<'_>) -> laravel::Result<()> {
    let NewDeviceGrant {
        id,
        device_hash,
        user_code_hash,
        device_name,
        scopes,
        lifetime_seconds,
        poll_interval,
    } = grant;
    let scopes = serde_json::to_string(scopes)?;
    db::query!("DELETE FROM public.identity_device_grants WHERE expires_at <= now()")
        .delete()
        .await?;
    db::query!(
        "INSERT INTO public.identity_device_grants
        (id, device_hash, user_code_hash, device_name, scopes, expires_at, next_poll_at, poll_interval)
        VALUES ({id}, {device_hash}, {user_code_hash}, {device_name}, {scopes}::jsonb,
                now() + {lifetime_seconds} * INTERVAL '1 second',
                now() + {poll_interval} * INTERVAL '1 second', {poll_interval})"
    )
    .insert()
    .await?;
    Ok(())
}

/// Read a pending grant by its user code. The lookup comes before any workspace
/// is chosen, so the caller must have a signed-in human and limit the attempts.
pub(crate) async fn pending_device_grant(hash: &str) -> laravel::Result<Option<PendingDevice>> {
    db::query!(
        "SELECT id, device_name, scopes::text AS scopes,
                to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS expires_at
        FROM public.identity_device_grants
        WHERE user_code_hash = {hash}
          AND user_id IS NULL AND denied_at IS NULL AND expires_at > now()"
    )
    .select_one()
    .await?
    .map(|row| pending_device(&row))
    .transpose()
}

/// Answer a pending grant. An approver binds it to themselves and to the
/// workspace they chose, and the caller checks the returned scopes against
/// their role in the same transaction. Without an approver the grant is denied
/// and stays until the device reads that or it expires.
pub(crate) async fn answer_device_grant(
    hash: &str,
    approver: Option<(&WorkspaceScope, &str)>,
) -> laravel::Result<Option<PendingDevice>> {
    let denied = approver.is_none();
    let (workspace, user) = approver.map(|(scope, user)| (scope.id(), user)).unzip();
    db::query!(
        "UPDATE public.identity_device_grants SET workspace_id = {workspace}, user_id = {user},
                denied_at = CASE WHEN {denied} THEN now() END
        WHERE user_code_hash = {hash}
          AND user_id IS NULL AND denied_at IS NULL AND expires_at > now()
        RETURNING id, device_name, scopes::text AS scopes,
                  to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS expires_at"
    )
    .update_returning()
    .await?
    .map(|row| pending_device(&row))
    .transpose()
}

fn pending_device(row: &db::Row) -> laravel::Result<PendingDevice> {
    Ok(PendingDevice {
        id: row.try_get("id")?,
        device_name: row.try_get("device_name")?,
        scopes: serde_json::from_str(&row.try_get::<String>("scopes")?)?,
        expires_at: row.try_get("expires_at")?,
    })
}

/// Atomically advance polling or consume an answered device authorization.
/// The new personal token only exists if the one-time exchange commits.
pub(crate) async fn exchange_device_grant(
    device_hash: &str,
    secret: String,
    hash: String,
) -> laravel::Result<DevicePoll> {
    db::transaction(async move |_| {
        let row = db::query!(
            "SELECT id, workspace_id, user_id, device_name, scopes::text AS scopes,
                    denied_at IS NOT NULL AS denied, next_poll_at > now() AS too_fast
            FROM public.identity_device_grants
            WHERE device_hash = {device_hash} AND expires_at > now() FOR UPDATE"
        )
        .select_one()
        .await?;
        let Some(row) = row else {
            return Ok(DevicePoll::Expired);
        };
        let denied = row.try_get::<bool>("denied")?;
        let too_fast = row.try_get::<bool>("too_fast")?;
        let answer = row
            .try_get::<Option<Uuid>>("workspace_id")?
            .zip(row.try_get::<Option<String>>("user_id")?);
        let outcome = match answer {
            _ if denied => DevicePoll::Denied,
            Some((workspace, user)) if !too_fast => {
                let device = ApprovedDevice {
                    id: row.try_get("id")?,
                    workspace,
                    user,
                    name: row.try_get("device_name")?,
                    scopes: serde_json::from_str(&row.try_get::<String>("scopes")?)?,
                };
                match issue_grant_token(&device, &hash).await? {
                    Some((metadata, workspace)) => DevicePoll::Issued(Box::new(IssuedDevice {
                        token: IssuedToken { metadata, secret },
                        workspace,
                    })),
                    None => DevicePoll::Denied,
                }
            }
            _ => {
                // RFC 8628: a device that polls too fast waits 5 seconds longer from now on.
                let added: i32 = if too_fast { 5 } else { 0 };
                db::query!(
                    "UPDATE public.identity_device_grants SET
                        poll_interval = LEAST(poll_interval + {added}, 600),
                        next_poll_at = now() + LEAST(poll_interval + {added}, 600) * INTERVAL '1 second'
                    WHERE device_hash = {device_hash}"
                )
                .update()
                .await?;
                return Ok(if too_fast {
                    DevicePoll::SlowDown
                } else {
                    DevicePoll::Pending
                });
            }
        };
        db::query!("DELETE FROM public.identity_device_grants WHERE device_hash = {device_hash}")
            .delete()
            .await?;
        Ok(outcome)
    })
    .await
}

/// Revoke an approved host's live credentials for the workspace kill switch.
pub(crate) async fn revoke_host_tokens(workspace: Uuid, host: Uuid) -> laravel::Result<u64> {
    db::query!(
        "UPDATE public.identity_tokens SET revoked_at = now()
        WHERE workspace_id = {workspace} AND host_id = {host} AND kind = 'host' AND revoked_at IS NULL"
    )
    .update()
    .await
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
pub(crate) async fn codex_token() -> laravel::Result<Option<crate::models::integrations::codex::CodexToken>> {
    db::query!(
        "SELECT id, access_token, refresh_token, expires_at, account_id, email, token_data, updated_at
        FROM public.codex_tokens ORDER BY created_at DESC NULLS LAST, id DESC LIMIT 1"
    )
    .select_one_as()
    .await
}

/// Save encrypted credentials while holding the installation token lock.
pub(crate) async fn save_codex_token(row: crate::models::integrations::codex::CodexToken) -> laravel::Result<()> {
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
        db::query!(
            "INSERT INTO public.codex_tokens
            (access_token, refresh_token, expires_at, account_id, email, token_data, created_at, updated_at)
            VALUES ({access_token}, {refresh_token}, {expires_at}, {account_id}, {email}, {token_data}, now(), now())"
        )
        .insert()
        .await?;
    } else {
        db::query!(
            "UPDATE public.codex_tokens SET access_token = {access_token}, refresh_token = {refresh_token},
            expires_at = {expires_at}, account_id = {account_id}, email = {email}, token_data = {token_data},
            updated_at = now() WHERE id = {id}"
        )
        .statement()
        .await?;
    }
    Ok(())
}

/// Clear the installation token store under the same lock as refresh.
pub(crate) async fn clear_codex_token() -> laravel::Result<()> {
    codex_transition(async || {
        db::query!("DELETE FROM public.codex_tokens").statement().await?;
        Ok(())
    })
    .await
}

/// Resolve a presented gateway bearer digest to its workspace and ID before
/// the caller can obtain a scope. No other key metadata crosses this lookup.
pub(crate) async fn gateway_key_scope(hash: &str) -> laravel::Result<Option<(WorkspaceScope, Uuid)>> {
    let row = db::query!("SELECT workspace_id, id FROM public.ai_gateway_api_keys WHERE key_hash = {hash}")
        .select_one()
        .await?;
    row.map(|row| Ok((WorkspaceScope::new(row.try_get("workspace_id")?), row.try_get("id")?)))
        .transpose()
}
