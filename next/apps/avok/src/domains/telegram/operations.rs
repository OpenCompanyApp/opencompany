//! Inspect and repair one authorized Telegram connection. Recovery never
//! replays settled messages or resends a potentially delivered request blindly.

use laravel::{
    http::StatusCode,
    str::Uuid,
    time::{Span, Timestamp},
};
use serde_json::{Value, json};

use super::{deliver::SendDelivery, receipt::ProcessReceipt};
use crate::{
    http::{
        api_v1::{ErrorCode, problem},
        auth::AuthorizedWorkspace,
    },
    models::{telegram, workspace_scope::WorkspaceScope},
};

/// Evaluate the shared policy against current workspace facts. The caller has
/// already established a browser or Telegram identity and any token scopes.
pub(crate) fn require(
    workspace: &AuthorizedWorkspace,
    actor: &str,
    action: &str,
) -> laravel::Result<()> {
    let facts = workspace.facts();
    let decision = opencompany_authz::decide(
        &opencompany_authz::Request {
            actor: Some(actor.to_owned()),
            workspace: Some(workspace.scope().id().to_string()),
            action: action.to_owned(),
            ..Default::default()
        },
        facts,
    );
    if decision.effect != opencompany_authz::Effect::Allow {
        return Err(problem(
            StatusCode::FORBIDDEN,
            ErrorCode::AuthorizationReason(decision.reason_code.into()),
            decision.reason,
        ));
    }
    Ok(())
}

/// Resolve the connection selected by the workspace integrations area.
pub(crate) async fn setting(scope: &WorkspaceScope) -> laravel::Result<String> {
    Ok(telegram::default_setting(scope)
        .await?
        .ok_or_else(|| laravel::abort(404))?
        .id)
}

/// Secret-free persisted profile and failure totals used by integrations.
pub(crate) async fn diagnostics(scope: &WorkspaceScope, setting: &str) -> laravel::Result<Value> {
    let profile = telegram::profile(scope, setting).await?;
    let since = Timestamp::now() - Span::new().hours(24);
    let stale = profile
        .as_ref()
        .and_then(|row| row.last_health_checked_at)
        .is_none_or(|last| last < since);
    Ok(json!({
        "profile": profile_resource(profile.as_ref()),
        "failed_receipts_24h": telegram::failed_receipts(scope, setting, since).await?,
        "failed_deliveries_24h": telegram::failed_deliveries(scope, setting, since).await?,
        "stale_health_profile": stale,
        "repair_candidate_count": telegram::expired_count(scope, setting).await?,
    }))
}

/// Credential-free profile shared by diagnostics and setup responses.
pub(crate) fn profile_resource(profile: Option<&telegram::Profile>) -> Value {
    json!({
        "bot_id": profile.and_then(|row| row.bot_id.as_deref()),
        "bot_username": profile.and_then(|row| row.bot_username.as_deref()),
        "webhook_url": profile.and_then(|row| row.webhook_url.as_deref()).filter(|url| safe_webhook_url(url)),
        "health_status": profile.map(|row| &row.health_status),
        "command_sync_status": profile.map(|row| &row.command_sync_status),
        "profile_sync_status": profile.map(|row| &row.profile_sync_status),
        "pending_update_count": profile.and_then(|row| row.pending_update_count),
        "last_health_checked_at": profile.and_then(|row| row.last_health_checked_at).map(|time| time.to_string()),
    })
}

/// Old stored webhook URLs may contain credentials in a query or userinfo.
pub(crate) fn safe_webhook_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

/// Persist a replay request in the caller's idempotent transaction. The target
/// is reloaded under the same workspace lock used by the receive worker.
pub(crate) async fn replay(scope: &WorkspaceScope, setting: &str, id: Uuid) -> laravel::Result<()> {
    scope
        .serialize(async || {
            let row = telegram::receipt(scope, id)
                .await?
                .filter(|row| row.integration_setting_id == setting)
                .ok_or_else(|| laravel::abort(404))?;
            if row.avok_event.is_none() || matches!(row.status.as_str(), "processed" | "untrusted")
            {
                return Err(conflict("This Telegram receipt cannot be replayed."));
            }
            telegram::replay(scope, &row).await?;
            ProcessReceipt {
                workspace: scope.id(),
                id,
            }
            .dispatch()
            .await?;
            Ok(())
        })
        .await
}

/// Retry an explicitly rejected operation. An ambiguous timeout needs
/// inspection in Telegram because the Bot API has no idempotency key.
pub(crate) async fn retry(scope: &WorkspaceScope, setting: &str, id: Uuid) -> laravel::Result<()> {
    scope
        .serialize(async || {
            let row = telegram::delivery(scope, id)
                .await?
                .filter(|row| row.integration_setting_id == setting)
                .ok_or_else(|| laravel::abort(404))?;
            if row.avok_key.is_none() || !matches!(row.status.as_str(), "failed" | "blocked") {
                return Err(conflict("This Telegram delivery cannot be safely retried."));
            }
            telegram::delivery_state(scope, row.id, "pending", Some(Timestamp::now()), None)
                .await?;
            SendDelivery {
                workspace: scope.id(),
                id,
            }
            .dispatch()
            .await?;
            Ok(())
        })
        .await
}

/// Execute only local repairs here. Every target remains in the verified bot's workspace.
pub(crate) async fn repair_local(
    scope: &WorkspaceScope,
    setting: &str,
    actions: &[String],
) -> laravel::Result<()> {
    scope
        .serialize(async || {
            for action in actions {
                match action.as_str() {
                    "expire_interactions" => telegram::close_expired(scope, setting).await?,
                    "repair_conversations" => telegram::detach_invalid(scope, setting).await?,
                    _ => {
                        return Err(crate::domains::chat::invalid(
                            "actions",
                            "Choose valid local Telegram repairs.",
                        ));
                    }
                }
            }
            Ok(())
        })
        .await
}

/// Validate that a retry target belongs to the active bot before replay lookup.
pub(crate) async fn require_recovery_target(
    scope: &WorkspaceScope,
    setting: &str,
    id: Uuid,
    receipt: bool,
) -> laravel::Result<()> {
    let exists = if receipt {
        telegram::receipt(scope, id)
            .await?
            .is_some_and(|row| row.integration_setting_id == setting)
    } else {
        telegram::delivery(scope, id)
            .await?
            .is_some_and(|row| row.integration_setting_id == setting)
    };
    if exists {
        Ok(())
    } else {
        Err(laravel::abort(404))
    }
}

fn conflict(message: &'static str) -> laravel::Error {
    problem(StatusCode::CONFLICT, ErrorCode::Conflict, message)
}

/// Resolve a real private Telegram destination for the authenticated human.
/// A test send cannot target a supplied chat ID or a different linked user.
pub(crate) async fn queue_test(
    workspace: &AuthorizedWorkspace,
    human: &str,
    setting: &str,
    key: &str,
) -> laravel::Result<telegram::Delivery> {
    use crate::{
        domains::chat::{ChatAccess, invalid},
        models::global_tables,
    };
    use opencompany_channels::{ConversationKind, Destination};
    let scope = workspace.scope();
    scope
        .serialize(async || {
            for external in global_tables::telegram_external_ids(human).await? {
                let to = Destination {
                    channel: external,
                    thread: None,
                    kind: ConversationKind::Direct,
                };
                let Some(lane) = telegram::conversation_for_destination(scope, setting, &to)
                    .await?
                    .filter(|lane| lane.active() && lane.destination() == to)
                else {
                    continue;
                };
                let Some(channel) = &lane.channel_id else {
                    continue;
                };
                ChatAccess::human(workspace, human)
                    .readable_channel(channel)
                    .await?;
                let delivery = super::deliver::record_digest(
                    scope,
                    setting,
                    key,
                    &lane,
                    channel,
                    human,
                    "OpenCompany Telegram test message.".to_owned(),
                )
                .await?;
                return telegram::delivery(scope, delivery)
                    .await?
                    .ok_or_else(|| laravel::abort(404));
            }
            Err(invalid(
                "telegram",
                "Link your account and send a private message to the bot first.",
            ))
        })
        .await
}
