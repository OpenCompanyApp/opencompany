//! Account linking starts from a verified private Telegram chat and is
//! finalized only by an authenticated human with current tenant membership.

use laravel::{
    container::Inject,
    http::{Redirect, Request},
    routing::Params,
    str::Uuid,
    time::{Span, Timestamp},
};
use serde::Deserialize;

use super::settings::{ChatAdapterSettings, StoredSettings};
use crate::{
    http::{
        auth::{Authentication, AuthorizedWorkspace, Principal},
        handlers::spa::Spa,
    },
    models::{global_tables, telegram, workspace_scope::WorkspaceScope},
};

/// Generate a short-lived URL bound to this workspace and unguessable token.
pub(super) async fn issue(
    scope: &WorkspaceScope,
    setting: &str,
    actor: &opencompany_channels::Actor,
) -> laravel::Result<String> {
    let expires = Timestamp::now() + Span::new().minutes(10);
    let link = telegram::issue_link(
        scope,
        setting,
        &actor.id,
        actor.username.as_deref(),
        expires,
    )
    .await?;
    Ok(laravel::url::temporary_signed_route(
        claim,
        expires,
        [("workspace", scope.id().to_string()), ("token", link.token)],
    )?
    .to_string())
}

#[derive(Deserialize)]
pub(crate) struct LinkPath {
    token: String,
}

/// Redeem the signed URL from the browser session. An account already claimed
/// by another human cannot be moved, even from a second workspace.
pub(crate) async fn claim(
    principal: Result<Principal, laravel::Error>,
    spa: Inject<Spa>,
    Params(path): Params<LinkPath>,
    request: Request,
) -> laravel::Result<Redirect> {
    let query: std::collections::BTreeMap<_, _> =
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes()).collect();
    if !query.contains_key("expires") || !request.has_valid_signature() {
        return Err(laravel::abort(403));
    }
    let principal = match principal {
        Ok(principal) => principal,
        Err(error) if error.status().as_u16() == 401 => {
            let redirect = request
                .uri()
                .path_and_query()
                .map_or("/telegram/link", |uri| uri.as_str());
            let redirect =
                percent_encoding::utf8_percent_encode(redirect, percent_encoding::NON_ALPHANUMERIC);
            return Ok(Redirect::to(format!(
                "{}/login?redirect={redirect}",
                spa.base_path().trim_end_matches('/')
            )));
        }
        Err(error) => return Err(error),
    };
    if !matches!(principal.authentication(), Authentication::Session)
        || global_tables::account(principal.id())
            .await?
            .is_none_or(|account| account.verified.is_none())
    {
        return Err(laravel::abort(403));
    }
    let workspace_id = query
        .get("workspace")
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| laravel::abort(403))?;
    let workspace = AuthorizedWorkspace::read(&principal, workspace_id).await?;
    let scope = workspace.scope();
    let result = scope
        .serialize(async || {
            let link = telegram::link(scope, &path.token)
                .await?
                .ok_or_else(|| laravel::abort(404))?;
            if link.resolved_at.is_some() {
                return Ok(
                    if link.resolved_by_id.as_deref() == Some(principal.id())
                        && link.final_status.as_deref() == Some("linked")
                    {
                        "linked=1"
                    } else {
                        "link_error=invalid"
                    },
                );
            }
            if link
                .expires_at
                .is_none_or(|expires| expires <= Timestamp::now())
            {
                return Ok("link_error=expired");
            }
            let Some(connection) = StoredSettings
                .connection(scope, &link.integration_setting_id)
                .await?
            else {
                return Err(laravel::abort(404));
            };
            let payload = link.payload.ok_or_else(|| laravel::abort(404))?;
            let external = payload["telegram_user_id"]
                .as_str()
                .filter(|id| connection.config.permits(id))
                .ok_or_else(|| laravel::abort(404))?;
            if !global_tables::link_telegram_identity(
                principal.id(),
                external,
                payload["display_name"].as_str(),
            )
            .await?
            {
                return Ok("link_error=conflict");
            }
            telegram::linked(scope, link.id, principal.id()).await?;
            Ok("linked=1")
        })
        .await?;
    let (_, slug) = global_tables::telegram_workspace_label(scope).await?;
    let slug = percent_encoding::utf8_percent_encode(&slug, percent_encoding::NON_ALPHANUMERIC);
    Ok(Redirect::to(format!(
        "{}/w/{slug}/integrations?{result}",
        spa.base_path().trim_end_matches('/')
    )))
}
