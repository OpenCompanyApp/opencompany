//! Translate PHP approval contexts to native, independently governed operations.
//! PHP execution ledger payloads contain results, including parked receipts.
//! They must never be treated as arguments or as consent for a new dispatch.

use laravel::{http::StatusCode, str::Uuid};
use opencompany_authz::{
    Effect, Request,
    facts::{Context, ToolContext as PolicyContext},
    policy::ActionClass,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::{
        chat::{self, ChatAccess, MessageActor, MessageDraft},
        events::EventLog,
    },
    http::auth::runtime_facts,
    models::{
        chat::ChannelKind,
        runtime::{self, RuntimeApproval},
        workspace_scope::WorkspaceScope,
    },
};

/// The only supported legacy send shape. PHP uses camelCase for wrapped
/// built-ins and can retain snake_case for a Code Mode callback.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendMessage<'a> {
    #[serde(rename = "channelId", alias = "channel_id")]
    channel: &'a str,
    content: &'a str,
}

/// Execute a supported imported approval inside the pending decision's
/// transaction. This dispatch only writes Avok's message and event store.
pub(crate) async fn execute(
    scope: &WorkspaceScope,
    row: &RuntimeApproval,
) -> laravel::Result<Option<Value>> {
    let Some(context) = row
        .tool_execution_context
        .as_ref()
        .filter(|data| data.is_object() && data.get("runtime").is_none())
    else {
        return Ok(None);
    };
    if row.status != "approved" || context.get("execution").is_some() {
        return Ok(None);
    }

    let disposition = match dispatch(scope, row, context).await {
        Ok(result) => result,
        Err(error)
            if matches!(
                error.status(),
                StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
            ) =>
        {
            "denied"
        }
        Err(error) if error.status() == StatusCode::UNPROCESSABLE_ENTITY => "invalid",
        Err(error) => return Err(error),
    };
    let mut context = context.clone();
    context["execution"] = json!({"disposition":disposition});
    Ok(Some(context))
}

/// Only explicit native adapters may execute imported input. Recheck the
/// represented human, the agent's current tool rule and the scoped target
/// before entering the messenger. No saved Ruby source or arbitrary tool
/// slug can become a dispatch target.
async fn dispatch(
    scope: &WorkspaceScope,
    row: &RuntimeApproval,
    context: &Value,
) -> laravel::Result<&'static str> {
    if row.kind != "action"
        || context["tool_slug"].as_str() != Some("send_channel_message")
        || context.get("vfs_approval").is_some()
        || context.get("vfs_meta").is_some()
        || context.get("account").is_some_and(|value| !value.is_null())
    {
        return Ok("unavailable");
    }
    let Some(params) = context
        .get("parameters")
        .and_then(|value| SendMessage::deserialize(value).ok())
    else {
        return Ok("invalid");
    };
    if let Some(workspace) = context.get("workspace_id")
        && workspace.as_str().and_then(|id| id.parse::<Uuid>().ok()) != Some(scope.id())
    {
        return Ok("denied");
    }
    let represented = match context.get("on_behalf_of_user_id") {
        None | Some(Value::Null) => None,
        Some(value) => match value
            .as_str()
            .filter(|id| !id.is_empty() && !id.contains('\0'))
        {
            Some(id) => Some(id),
            None => return Ok("denied"),
        },
    };

    let agent = &row.requester_id;
    let mut facts = Box::pin(runtime_facts(scope, agent, represented)).await?;
    let access = ChatAccess::for_agent(scope, agent, represented).await?;
    let channel = access.readable_channel(params.channel).await?;
    let class = if ChannelKind::from_storage(&channel.r#type)? == ChannelKind::External {
        ActionClass::ExternalSend
    } else {
        ActionClass::ReversibleEdit
    };
    facts.context = Context::Tool(PolicyContext {
        action_class: class,
        explicit_permission: runtime::tool_permission(scope, agent, "send_channel_message").await?,
        ..PolicyContext::default()
    });
    let decision = opencompany_authz::decide(
        &Request {
            workspace: Some(scope.id().to_string()),
            actor: Some(agent.clone()),
            on_behalf_of: represented.map(str::to_owned),
            action: "tool.invoke".into(),
        },
        &facts,
    );
    // The human answer satisfies an ask only for this exact stored operation.
    if decision.effect == Effect::Deny {
        return Ok("denied");
    }

    let draft = MessageDraft::new(params.content, None, &[])
        .map_err(|error| chat::invalid(error.field(), error.to_string()))?;
    let events = laravel::resolve::<EventLog>().await?;
    Box::pin(chat::post_message(
        &events,
        MessageActor::Agent {
            workspace: scope,
            agent_id: agent,
            on_behalf_of: represented,
            run_id: None,
        },
        params.channel,
        draft,
    ))
    .await?;
    Ok("posted")
}
