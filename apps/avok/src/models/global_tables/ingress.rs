//! Lookups for callbacks and messages that arrive before a workspace is known.

use laravel::{db, str::Uuid};

use crate::models::workspace_scope::WorkspaceScope;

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

/// Resolve a public calendar capability without exposing any other subscriptions.
pub(in crate::models) async fn calendar_feed_subject(
    token: &str,
) -> laravel::Result<Option<(Uuid, Uuid)>> {
    let Some(row) =
        db::query!("SELECT workspace_id, id FROM public.calendar_feeds WHERE token = {token}")
            .select_one()
            .await?
    else {
        return Ok(None);
    };
    Ok(Some((row.try_get("workspace_id")?, row.try_get("id")?)))
}

/// Sum only one workspace's object-backed bytes. A file's current object
/// also has a version row, so count the row only once. Old inline versions
/// may live in the database, but do not consume object storage quota.
pub(in crate::models) async fn file_storage_bytes(scope: &WorkspaceScope) -> laravel::Result<i64> {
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

/// Resolve credential candidates at ingress before any workspace is known.
/// The caller verifies the exact provider proof and discards ambiguous matches
/// before constructing a scope. This projection never leaves the server.
pub(crate) async fn telegram_connections() -> laravel::Result<Vec<crate::models::telegram::Setting>>
{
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
