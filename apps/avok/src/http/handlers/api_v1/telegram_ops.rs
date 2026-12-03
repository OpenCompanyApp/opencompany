//! Inspect and recover the authorized workspace's configured Telegram bot.

use laravel::{
    http::{Json, Request, Response, StatusCode},
    pagination::CursorPaginator,
    routing::Params,
    str::Uuid,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::{chat::invalid, telegram::operations},
    http::{
        api_v1::{CursorMeta, CursorPage, CursorQuery},
        auth::{AuthorizedWorkspace, Principal},
    },
    models::telegram,
};

use super::replay;

#[derive(Deserialize)]
pub(crate) struct RecoveryPath {
    receipt: Option<String>,
    delivery: Option<String>,
}

/// Inspect the selected Telegram bot's current local state.
pub(crate) async fn diagnostics(
    workspace: AuthorizedWorkspace,
    principal: Principal,
) -> laravel::Result<Json<Value>> {
    crate::domains::workspace_admin::authorize(
        &workspace,
        &principal,
        "settings.read",
        workspace.facts(),
    )
    .await?;
    let scope = workspace.scope();
    Ok(Json(
        operations::diagnostics(scope, &operations::setting(scope).await?).await?,
    ))
}

/// List receipt metadata. Authenticated webhook payloads remain server-private.
pub(crate) async fn receipts(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<CursorPage<Value>>> {
    crate::domains::workspace_admin::authorize(
        &workspace,
        &principal,
        "settings.read",
        workspace.facts(),
    )
    .await?;
    let scope = workspace.scope();
    let query = cursor_query(&request)?;
    super::chat::pagination::validate_time_key_cursor(
        query.cursor.as_deref(),
        "telegram_update_receipts",
        "received_at",
        true,
    )?;
    let rows = telegram::receipts(
        scope,
        &operations::setting(scope).await?,
        query.validated_limit()?.into(),
        query.cursor.as_deref(),
    )
    .await?;
    Ok(Json(page(rows, |row| {
        json!({"id": row.id, "update_id": row.update_id, "update_type": row.update_type,
        "status": row.status, "retry_count": row.retry_count, "received_at": row.received_at.to_string(),
        "processed_at": row.processed_at.map(|time| time.to_string())})
    })))
}

/// List delivery metadata with no message text or provider credentials.
pub(crate) async fn deliveries(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<CursorPage<Value>>> {
    crate::domains::workspace_admin::authorize(
        &workspace,
        &principal,
        "settings.read",
        workspace.facts(),
    )
    .await?;
    let scope = workspace.scope();
    let query = cursor_query(&request)?;
    super::chat::pagination::validate_time_key_cursor(
        query.cursor.as_deref(),
        "telegram_deliveries",
        "delivery_history_at",
        true,
    )?;
    let rows = telegram::deliveries(
        scope,
        &operations::setting(scope).await?,
        query.validated_limit()?.into(),
        query.cursor.as_deref(),
    )
    .await?;
    Ok(Json(page(rows, |row| delivery_resource(&row))))
}

fn delivery_resource(row: &telegram::Delivery) -> Value {
    json!({"id": row.id, "chat_id": row.chat_id, "telegram_message_id": row.telegram_message_id,
        "method": row.request_payload.as_ref().and_then(crate::domains::telegram::deliver::method),
        "status": row.status, "attempts": row.attempts, "created_at": row.created_at.map(|time| time.to_string()),
        "sent_at": row.sent_at.map(|time| time.to_string())})
}

/// Schedule one receipt replay or safe delivery retry with shared idempotency.
pub(crate) async fn recover(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<RecoveryPath>,
    request: Request,
) -> laravel::Result<StatusCode> {
    crate::domains::workspace_admin::authorize(
        &workspace,
        &principal,
        "settings.update",
        workspace.facts(),
    )
    .await?;
    let scope = workspace.scope();
    let setting = operations::setting(scope).await?;
    let id = Uuid::parse_str(
        path.receipt
            .as_deref()
            .or(path.delivery.as_deref())
            .ok_or_else(|| laravel::abort(404))?,
    )
    .map_err(|_| laravel::abort(404))?;
    let receipt = path.receipt.is_some();
    operations::require_recovery_target(scope, &setting, id, receipt).await?;
    let (status, _) = replay::command(scope, principal.id(), &request, &json!(id), || {
        Box::pin(async {
            if receipt {
                operations::replay(scope, &setting, id).await?;
            } else {
                operations::retry(scope, &setting, id).await?;
            }
            Ok((StatusCode::ACCEPTED, Json(Value::Null)))
        })
    })
    .await?;
    Ok(status)
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Repair {
    actions: Option<Vec<String>>,
}

/// Close expired interactions and return refreshed diagnostics in the same commit.
pub(crate) async fn repair(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    config: laravel::container::Inject<crate::domains::telegram::settings::TelegramSettings>,
    request: Request,
) -> laravel::Result<Response> {
    crate::domains::workspace_admin::authorize(
        &workspace,
        &principal,
        "settings.update",
        workspace.facts(),
    )
    .await?;
    let repair: Repair = if request.header("content-type").is_some() {
        serde_json::from_value(request.json()?)
            .map_err(|_| invalid("actions", "Choose valid Telegram repairs."))?
    } else {
        Repair::default()
    };
    let mut actions = repair
        .actions
        .unwrap_or_else(|| vec!["expire_interactions".into(), "repair_conversations".into()]);
    if actions.is_empty()
        || actions.len() > 3
        || actions.iter().any(|action| {
            !matches!(
                action.as_str(),
                "expire_interactions" | "repair_conversations" | "repair_webhook"
            )
        })
    {
        return Err(invalid("actions", "Choose valid Telegram repairs."));
    }
    actions.sort();
    let mut local = actions.clone();
    local.dedup();
    if local.len() != actions.len() {
        return Err(invalid("actions", "Choose each Telegram repair once."));
    }
    local.retain(|action| action != "repair_webhook");
    let scope = workspace.scope();
    let setting = operations::setting(scope).await?;
    let (status, body) = replay::command(scope, principal.id(), &request, &json!(actions), || {
        Box::pin(async {
            if actions.iter().any(|action| action == "repair_webhook") {
                use crate::domains::telegram::setup;
                setup::run(scope, &setting, &config, setup::Action::Register).await?;
            }
            operations::repair_local(scope, &setting, &local).await?;
            Ok((
                StatusCode::OK,
                Json(operations::diagnostics(scope, &setting).await?),
            ))
        })
    })
    .await?;
    Ok(Response::new((status, body)))
}

fn cursor_query(request: &Request) -> laravel::Result<CursorQuery> {
    let mut limit = None;
    let mut cursor = None;
    for (name, value) in
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
    {
        match name.as_ref() {
            "limit" => {
                limit = Some(
                    value
                        .parse()
                        .map_err(|_| invalid("limit", "Enter an integer between 1 and 100."))?,
                )
            }
            "cursor" => cursor = Some(value.into_owned()),
            _ => {}
        }
    }
    Ok(CursorQuery { limit, cursor })
}

fn page<Row>(rows: CursorPaginator<Row>, project: impl FnMut(Row) -> Value) -> CursorPage<Value> {
    let meta = CursorMeta {
        next_cursor: rows.next_cursor(),
        prev_cursor: rows.previous_cursor(),
        has_more: rows.has_more_pages(),
    };
    CursorPage {
        data: rows.into_items().into_iter().map(project).collect(),
        meta,
    }
}

/// Refresh one bot's health without mutating its Telegram configuration.
pub(crate) async fn health(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    config: laravel::container::Inject<crate::domains::telegram::settings::TelegramSettings>,
) -> laravel::Result<Json<Value>> {
    use crate::domains::{telegram::setup, workspace_admin};
    workspace_admin::authorize(&workspace, &principal, "settings.update", workspace.facts())
        .await?;
    let scope = workspace.scope();
    Ok(Json(
        setup::run(
            scope,
            &operations::setting(scope).await?,
            &config,
            setup::Action::Health,
        )
        .await?,
    ))
}

/// Apply webhook registration or command sync using the shared replay window.
pub(crate) async fn configure(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    config: laravel::container::Inject<crate::domains::telegram::settings::TelegramSettings>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    use crate::domains::{telegram::setup, workspace_admin};
    workspace_admin::authorize(&workspace, &principal, "settings.update", workspace.facts())
        .await?;
    let scope = workspace.scope();
    let setting = operations::setting(scope).await?;
    let action = if request.method() == laravel::http::Method::PUT {
        setup::Action::Register
    } else {
        setup::Action::Sync
    };
    let (_, body) = replay::command(scope, principal.id(), &request, &json!(null), || {
        Box::pin(async {
            Ok((
                StatusCode::OK,
                Json(setup::run(scope, &setting, &config, action).await?),
            ))
        })
    })
    .await?;
    Ok(body)
}

/// Queue one diagnostic send to the caller's own linked private chat.
pub(crate) async fn test_delivery(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Response> {
    use sha2::{Digest, Sha256};
    crate::domains::workspace_admin::authorize(
        &workspace,
        &principal,
        "settings.update",
        workspace.facts(),
    )
    .await?;
    let scope = workspace.scope();
    let setting = operations::setting(scope).await?;
    let fingerprint = Sha256::digest(serde_json::to_vec(&(
        principal.id(),
        request.header("idempotency-key"),
    ))?);
    let key = format!("test:{}", hex::encode(fingerprint));
    let (status, body) = replay::command(scope, principal.id(), &request, &Value::Null, || {
        Box::pin(async {
            let row = operations::queue_test(&workspace, principal.id(), &setting, &key).await?;
            Ok((
                StatusCode::CREATED,
                Json(json!({"target":row.chat_id,"delivery":delivery_resource(&row)})),
            ))
        })
    })
    .await?;
    Ok(Response::new((status, body)))
}

/// Rotate the owned bot's secret under a replayable intent. Staging commits
/// before the provider call, preserving ingress even if that call times out.
pub(crate) async fn rotate_secret(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    config: laravel::container::Inject<crate::domains::telegram::settings::TelegramSettings>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    use crate::domains::{
        telegram::{settings::stage_rotation, setup},
        workspace_admin,
    };
    workspace_admin::authorize(&workspace, &principal, "settings.update", workspace.facts())
        .await?;
    let scope = workspace.scope();
    let setting = operations::setting(scope).await?;
    let intent = replay::fingerprint(scope, principal.id(), &request)?;
    telegram::serialize_setup(scope, async || {
        let at = laravel::time::tz::TimeZone::UTC.to_datetime(laravel::now().timestamp());
        if crate::models::api_replays::receipt(scope, &intent, at)
            .await?
            .is_none()
        {
            stage_rotation(scope, &setting, &intent).await?;
        }
        Ok(())
    })
    .await?;
    let (_, body) = replay::command(scope, principal.id(), &request, &Value::Null, || {
        Box::pin(async {
            Ok((
                StatusCode::OK,
                Json(setup::rotate(scope, &setting, &config, &intent).await?),
            ))
        })
    })
    .await?;
    Ok(body)
}
