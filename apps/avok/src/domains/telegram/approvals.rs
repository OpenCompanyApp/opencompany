//! Notification projection for exact-call Work approvals. Telegram locates the
//! item and verifies the linked human, while Work owns the policy and mutation.

use laravel::{
    str::Uuid,
    time::{Span, Timestamp},
};
use opencompany_channels::{Actor, Button, ButtonAction, Card, CardKind, ConversationKind, Destination, RichText};
use serde_json::json;

use super::{
    deliver::{self, ReplyBinding},
    settings::Connection,
};
use crate::{
    domains::work::approvals::{self as work, ExceptionScope, Responder},
    http::auth::AuthorizedWorkspace,
    models::{
        global_tables,
        runtime::{self, AgentRun},
        telegram,
        workspace_scope::WorkspaceScope,
    },
};

/// Route parked approvals only to the private chat bound to the represented
/// human. Group destinations cannot display or act on an approval.
pub(crate) async fn notify(scope: &WorkspaceScope, run: &AgentRun, approvals: &[Uuid]) -> laravel::Result<()> {
    let (Some(trigger), Some(channel), Some(human)) = (
        run.trigger_message_id.as_deref(),
        run.channel_id.as_deref(),
        run.on_behalf_of_user_id.as_deref(),
    ) else {
        return Ok(());
    };
    let Some(mapping) = telegram::mapping_for_message(scope, channel, trigger).await? else {
        return Ok(());
    };
    let Some(external) = &mapping.avok_sender_id else {
        return Ok(());
    };
    let Some(lane) = telegram::conversation(scope, mapping.telegram_conversation_id)
        .await?
        .filter(|lane| {
            lane.active()
                && lane.channel_id.as_deref() == Some(channel)
                && lane.integration_setting_id == mapping.integration_setting_id
                && lane.destination().kind == ConversationKind::Direct
                && &lane.chat_id == external
        })
    else {
        return Ok(());
    };
    if global_tables::telegram_identity(external).await?.as_deref() != Some(human) {
        return Ok(());
    }
    let workspace = AuthorizedWorkspace::read_for_human(human, scope.id()).await?;
    crate::domains::chat::ChatAccess::human(&workspace, human)
        .readable_channel(channel)
        .await?;
    for id in approvals {
        let id_text = id.to_string();
        let key = format!("approval:{id}:{}", lane.id);
        scope
            .serialize(async || {
                if telegram::has_delivery(scope, &lane.integration_setting_id, &key).await? {
                    return Ok(());
                }
                let Some(row) = runtime::find_approval(scope, &id_text).await?.filter(|row| {
                    row.is_open() && row.run_id() == Some(run.id) && row.channel_id.as_deref() == Some(channel)
                }) else {
                    return Ok(());
                };
                let expires = Timestamp::now() + Span::new().minutes(15);
                let mut buttons = Vec::new();
                if work::can_resolve(&workspace, human, &row).await? {
                    let mut actions = Vec::new();
                    for (label, decision) in [("Approve", "approved"), ("Reject", "rejected")] {
                        let token = telegram::issue_approval(
                            scope,
                            &lane.integration_setting_id,
                            *id,
                            json!({"human": human, "external": external, "lane": lane.id, "decision": decision}),
                            expires,
                        )
                        .await?;
                        actions.push(Button {
                            label: label.to_owned(),
                            action: ButtonAction::Callback(format!("oa:{token}")),
                        });
                    }
                    buttons.push(actions);
                }
                let (_, slug) = global_tables::telegram_workspace_label(scope).await?;
                let fallback_url = approval_url(&slug, &id_text);
                deliver::record_approval(
                    scope,
                    &lane,
                    &id_text,
                    Card {
                        kind: CardKind::Approval {
                            reason: "An agent stopped before a governed action.".to_owned(),
                            source: "OpenCompany Work".to_owned(),
                            expires_in: (!buttons.is_empty()).then(|| "15 minutes".into()),
                        },
                        title: work::redact(&row.title).chars().take(240).collect(),
                        fields: vec![],
                        body: RichText::text(work::redact(&row.description).chars().take(800).collect::<String>()),
                        buttons,
                        fallback_url,
                    },
                    ReplyBinding {
                        lane: lane.id,
                        channel: channel.to_owned(),
                        agent: run.agent_id.clone(),
                        human: human.to_owned(),
                        external: external.clone(),
                    },
                    expires,
                )
                .await
            })
            .await?;
    }
    Ok(())
}

/// Resolve a signed provider callback only if the stored capability matches
/// the current user, private lane and Work request. Consume it after Work.
pub(super) async fn answer(
    scope: &WorkspaceScope,
    connection: &Connection,
    actor: &Actor,
    to: &Destination,
    callback: &str,
    token: &str,
) -> laravel::Result<()> {
    let response = resolve(scope, connection, actor, to, token).await;
    let message = match response {
        Ok(true) => "Decision recorded.",
        Ok(false) => "This action is unavailable.",
        Err(error) if matches!(error.status().as_u16(), 403 | 404 | 409 | 422) => "This action is unavailable.",
        Err(error) => return Err(error),
    };
    deliver::record_callback(scope, &connection.id, to, callback, message).await
}

async fn resolve(
    scope: &WorkspaceScope,
    connection: &Connection,
    actor: &Actor,
    to: &Destination,
    token: &str,
) -> laravel::Result<bool> {
    if to.kind != ConversationKind::Direct
        || to.channel != actor.id
        || token.len() != 32
        || !token.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Ok(false);
    }
    let Some(row) = telegram::open_approval(scope, &connection.id, token).await? else {
        return Ok(false);
    };
    let (Some(target), Some(payload)) = (row.target_id, row.payload) else {
        return Ok(false);
    };
    let Some(human) = payload["human"].as_str() else {
        return Ok(false);
    };
    let Some(lane) = telegram::conversation_for_destination(scope, &connection.id, to)
        .await?
        .filter(|lane| lane.active())
    else {
        return Ok(false);
    };
    if payload["external"].as_str() != Some(&actor.id)
        || payload["lane"].as_str().and_then(|id| Uuid::parse_str(id).ok()) != Some(lane.id)
        || global_tables::telegram_identity(&actor.id).await?.as_deref() != Some(human)
    {
        return Ok(false);
    }
    let target = target.to_string();
    let approval = runtime::find_approval(scope, &target)
        .await?
        .filter(|approval| approval.channel_id.is_some() && approval.channel_id == lane.channel_id);
    let Some(approval) = approval else {
        return Ok(false);
    };
    let Some(decision @ ("approved" | "rejected")) = payload["decision"].as_str() else {
        return Ok(false);
    };
    let workspace = AuthorizedWorkspace::read_for_human(human, scope.id()).await?;
    work::resolve(
        &workspace,
        Responder::TelegramHuman(human),
        &approval.id,
        decision,
        ExceptionScope::Once,
    )
    .await?;
    telegram::close_approval(scope, row.id, human, decision).await?;
    Ok(true)
}

pub(super) fn approval_url(slug: &str, id: &str) -> Option<String> {
    let base = laravel::config().app.url.to_string();
    let mut url = url::Url::parse(&base).ok()?;
    url.path_segments_mut()
        .ok()?
        .pop_if_empty()
        .extend(["w", slug, "approvals", id]);
    Some(url.into())
}
