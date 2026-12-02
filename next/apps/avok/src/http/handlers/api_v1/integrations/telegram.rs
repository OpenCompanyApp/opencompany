//! API v1 diagnostics and log reads for the selected Telegram bot.

use std::cmp::Reverse;

use laravel::{
    container::Inject,
    http::{Json, Request},
    str::Uuid,
    time::Timestamp,
};
use serde_json::Value;

use crate::{
    domains::integrations::{authorize, providers::AiSettings, telegram},
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
    },
    models::integrations::telegram as records,
};

use super::page::page;

/// Return the persisted bot profile and workspace diagnostic counts.
pub(crate) async fn diagnostics(
    workspace: AuthorizedWorkspace,
    principal: Principal,
) -> laravel::Result<Json<Value>> {
    authorize(&workspace, &principal, "settings.read")?;
    let scope = workspace.scope();
    let bot = telegram::active(scope).await?;
    Ok(Json(telegram::diagnostics(scope, &bot).await?))
}

/// Run a read-only Telegram health check and refresh the locally stored profile.
pub(crate) async fn health(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    providers: Inject<AiSettings>,
) -> laravel::Result<Json<Value>> {
    authorize(&workspace, &principal, "settings.update")?;
    let scope = workspace.scope();
    let bot = telegram::active(scope).await?;
    Ok(Json(telegram::health(scope, &bot, &providers.chat).await?))
}

/// List received events for this workspace's bot without inbound payloads.
pub(crate) async fn receipts(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<CursorPage<Value>>> {
    authorize(&workspace, &principal, "settings.read")?;
    let scope = workspace.scope();
    let bot = telegram::active(scope).await?;
    let page = page(
        &request,
        records::receipts(scope, &bot.id).await?,
        |row| Reverse((row.received_at.as_second(), row.id)),
        valid,
    )?;
    Ok(Json(CursorPage {
        data: page.data.into_iter().map(telegram::receipt).collect(),
        meta: page.meta,
    }))
}

/// List outbound events for this workspace's bot without message bodies.
pub(crate) async fn deliveries(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<CursorPage<Value>>> {
    authorize(&workspace, &principal, "settings.read")?;
    let scope = workspace.scope();
    let bot = telegram::active(scope).await?;
    let page = page(
        &request,
        records::deliveries(scope, &bot.id).await?,
        |row| Reverse((row.created_at.unwrap_or(Timestamp::MIN).as_second(), row.id)),
        valid,
    )?;
    Ok(Json(CursorPage {
        data: page.data.into_iter().map(telegram::delivery).collect(),
        meta: page.meta,
    }))
}

fn valid(cursor: &Reverse<(i64, Uuid)>) -> bool {
    Timestamp::from_second(cursor.0.0).is_ok()
}
