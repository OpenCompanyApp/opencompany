//! Mini App HTTP projections. Every request establishes a fresh verified launch
//! and checks current membership before reading a workspace resource.

use axum::{Json, extract::rejection::JsonRejection};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::{container::Inject, routing::Params, str::Uuid};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::{
        chat::invalid,
        telegram::{
            mini_app::{self, Session},
            settings::TelegramSettings,
        },
    },
    http::api_v1::{CursorMeta, CursorPage, CursorQuery},
    models::global_tables,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Discovery {
    init_data: String,
    cursor: Option<String>,
    limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Launch {
    init_data: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PanelInput {
    init_data: String,
    target_id: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Path {
    workspace: String,
    panel: Option<String>,
}

/// List the signed actor's bot-bound workspaces in workspace-ID order.
pub(crate) async fn workspaces(
    settings: Inject<TelegramSettings>,
    body: Result<Json<Discovery>, JsonRejection>,
) -> laravel::Result<Json<Value>> {
    let Json(input) = body.map_err(|_| invalid("body", "Invalid Mini App request body."))?;
    let query = CursorQuery {
        cursor: input.cursor,
        limit: input.limit,
    };
    let limit = query.validated_limit()? as usize;
    let ids = mini_app::sessions(&settings, checked(&input.init_data)?).await?;
    if ids.is_empty() {
        return Err(mini_app::unlinked());
    }
    let cursor = query.cursor.as_deref().map(decode_cursor).transpose()?;
    let ids = ids.into_values().collect::<Vec<_>>();
    let (start, end) = match cursor {
        Some((anchor, false)) => {
            let start = ids.partition_point(|session| session.workspace.scope().id() <= anchor);
            (start, (start + limit).min(ids.len()))
        }
        Some((anchor, true)) => {
            let end = ids.partition_point(|session| session.workspace.scope().id() < anchor);
            (end.saturating_sub(limit), end)
        }
        None => (0, limit.min(ids.len())),
    };
    let mut rows = Vec::new();
    for session in &ids[start..end] {
        let scope = session.workspace.scope();
        let (name, slug) = global_tables::telegram_workspace_label(scope).await?;
        rows.push(json!({"id": scope.id(), "name": name, "slug": slug,
            "role": role(session)?, "bot_username": session.connection.config.bot_username}));
    }
    let meta = CursorMeta {
        has_more: end < ids.len(),
        next_cursor: (end < ids.len())
            .then(|| encode_cursor(ids[end - 1].workspace.scope().id(), false)),
        prev_cursor: (start > 0 && start < ids.len())
            .then(|| encode_cursor(ids[start].workspace.scope().id(), true)),
    };
    Ok(Json(serde_json::to_value(CursorPage { data: rows, meta })?))
}

/// Return the verified user's workspace and the currently supported panels.
pub(crate) async fn context(
    settings: Inject<TelegramSettings>,
    Params(path): Params<Path>,
    body: Result<Json<Launch>, JsonRejection>,
) -> laravel::Result<Json<Value>> {
    let Json(input) = body.map_err(|_| invalid("body", "Invalid Mini App request body."))?;
    let session = session(&settings, &path.workspace, &input.init_data).await?;
    Ok(Json(context_resource(&session).await?))
}

async fn context_resource(session: &Session) -> laravel::Result<Value> {
    let scope = session.workspace.scope();
    let (name, slug) = global_tables::telegram_workspace_label(scope).await?;
    Ok(json!({
        "workspace": {"id": scope.id(), "name": name, "slug": slug},
        "user": user(session).await?,
        "telegram": {"user_id": session.external, "username": session.verified["user"]["username"].as_str(),
            "start_param": session.verified["start_param"].as_str(), "chat_type": session.verified["chat_type"].as_str()},
        "panels": ["identity", "approvals", "docs"]
    }))
}

/// Read a panel using the launch identity and no ambient browser session.
pub(crate) async fn panel(
    settings: Inject<TelegramSettings>,
    Params(path): Params<Path>,
    body: Result<Json<PanelInput>, JsonRejection>,
) -> laravel::Result<Json<Value>> {
    let Json(input) = body.map_err(|_| invalid("body", "Invalid Mini App request body."))?;
    let session = session(&settings, &path.workspace, &input.init_data).await?;
    Ok(Json(
        panel_resource(&session, path.panel.as_deref(), input.target_id.as_deref()).await?,
    ))
}

async fn panel_resource(
    session: &Session,
    panel: Option<&str>,
    target: Option<&str>,
) -> laravel::Result<Value> {
    if target.is_some_and(|id| id.is_empty() || id.contains('\0') || id.chars().count() > 255) {
        return Err(invalid("target_id", "Enter a valid target ID."));
    }
    if panel == Some("approvals") {
        return mini_app::approvals(session, target).await;
    }
    if panel == Some("docs") {
        return mini_app::documents(session, target).await;
    }
    if panel != Some("identity") || target.is_some() {
        return Err(laravel::abort(404));
    }
    let scope = session.workspace.scope();
    let (name, _) = global_tables::telegram_workspace_label(scope).await?;
    let display = global_tables::telegram_display_name(&session.external, &session.human).await?;
    Ok(json!({
        "type": "identity", "workspace": {"id": scope.id(), "name": name},
        "user": user(session).await?,
        "telegram": {"user_id": session.external, "username": session.verified["user"]["username"].as_str(), "display_name": display}
    }))
}

async fn session(
    settings: &TelegramSettings,
    workspace: &str,
    data: &str,
) -> laravel::Result<Session> {
    let mut sessions = mini_app::sessions(settings, checked(data)?).await?;
    let id = Uuid::parse_str(workspace).map_err(|_| laravel::abort(404))?;
    sessions.remove(&id).ok_or_else(|| laravel::abort(404))
}

fn checked(data: &str) -> laravel::Result<&str> {
    if data.is_empty() || data.len() > 16_384 {
        Err(invalid("init_data", "Enter signed Telegram launch data."))
    } else {
        Ok(data)
    }
}

fn role(session: &Session) -> laravel::Result<&'static str> {
    session
        .workspace
        .role()
        .map(|role| role.as_str())
        .ok_or_else(|| laravel::abort(404))
}

async fn user(session: &Session) -> laravel::Result<Value> {
    let human = global_tables::account(&session.human)
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    Ok(json!({"id": human.id, "name": human.name, "role": role(session)?}))
}

fn encode_cursor(id: Uuid, backwards: bool) -> String {
    URL_SAFE_NO_PAD.encode(format!("{}:{id}", u8::from(backwards)))
}

fn decode_cursor(cursor: &str) -> laravel::Result<(Uuid, bool)> {
    let parsed = URL_SAFE_NO_PAD
        .decode(cursor)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|value| {
            let (direction, id) = value.split_once(':')?;
            let backwards = match direction {
                "0" => false,
                "1" => true,
                _ => return None,
            };
            Uuid::parse_str(id).ok().map(|id| (id, backwards))
        });
    parsed.ok_or_else(|| invalid("cursor", "Enter a valid workspace cursor."))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recovery {
    init_data: String,
    command: String,
    target_id: String,
}

/// Schedule an operations recovery from a verified launch. The idempotency
/// intent excludes init_data so reopening the WebView can repeat a request.
pub(crate) async fn command(
    settings: Inject<TelegramSettings>,
    Params(path): Params<Path>,
    request: laravel::http::Request,
) -> laravel::Result<laravel::http::StatusCode> {
    use crate::domains::{
        telegram::operations,
        work::approvals::{self, ExceptionScope, Responder},
    };
    use laravel::http::{Json as LaravelJson, StatusCode};
    let input: Recovery = serde_json::from_value(request.json()?)
        .map_err(|_| invalid("command", "Enter a valid Telegram command."))?;
    let session = session(&settings, &path.workspace, &input.init_data).await?;
    operations::require(&session.workspace, &session.human, "workspace.write")?;
    if let Some(decision) = match input.command.as_str() {
        "approve_approval" => Some("approved"),
        "reject_approval" => Some("rejected"),
        _ => None,
    } {
        approvals::resolve(
            &session.workspace,
            Responder::TelegramHuman(&session.human),
            &input.target_id,
            decision,
            ExceptionScope::Once,
        )
        .await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    operations::require(&session.workspace, &session.human, "settings.update")?;
    let receipt = match input.command.as_str() {
        "replay_telegram_receipt" => true,
        "retry_telegram_delivery" => false,
        _ => return Err(invalid("command", "This Telegram command is unavailable.")),
    };
    let id = Uuid::parse_str(&input.target_id).map_err(|_| laravel::abort(404))?;
    let scope = session.workspace.scope();
    let setting = &session.connection.id;
    operations::require_recovery_target(scope, setting, id, receipt).await?;
    let (status, _) = super::replay::command(
        scope,
        &session.human,
        &request,
        &json!({"command": input.command, "target_id": id}),
        || {
            Box::pin(async {
                if receipt {
                    operations::replay(scope, setting, id).await?;
                } else {
                    operations::retry(scope, setting, id).await?;
                }
                Ok((StatusCode::ACCEPTED, LaravelJson(Value::Null)))
            })
        },
    )
    .await?;
    Ok(status)
}

#[derive(Deserialize)]
pub(crate) struct LegacyRequest {
    init_data: String,
    workspace_id: Option<String>,
    panel: Option<String>,
    target_id: Option<String>,
    action: Option<String>,
    approval_id: Option<String>,
    delivery_id: Option<String>,
    receipt_id: Option<String>,
}

/// The historical discovery response keeps its original envelope, but still
/// validates signatures before revealing any eligible workspace.
pub(crate) async fn legacy_workspaces(
    settings: Inject<TelegramSettings>,
    body: Result<Json<LegacyRequest>, JsonRejection>,
) -> laravel::Result<laravel::http::Response> {
    let Json(input) = body.map_err(|_| invalid("body", "Invalid Mini App request body."))?;
    let result = async {
        let sessions = mini_app::sessions(&settings, checked(&input.init_data)?).await?;
        let external = sessions
            .values()
            .next()
            .ok_or_else(mini_app::unlinked)?
            .external
            .clone();
        let mut rows = Vec::new();
        for session in sessions.into_values() {
            let scope = session.workspace.scope();
            let (name, slug) = global_tables::telegram_workspace_label(scope).await?;
            rows.push(json!({"id": scope.id(), "name": name, "slug": slug,
                "role": role(&session)?, "bot_username": session.connection.config.bot_username}));
        }
        rows.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        Ok(json!({"telegram": {"user_id":external}, "workspaces":rows}))
    }
    .await;
    legacy(result)
}

/// Resolve the same signed context while retaining the legacy response shape.
pub(crate) async fn legacy_session(
    settings: Inject<TelegramSettings>,
    body: Result<Json<LegacyRequest>, JsonRejection>,
) -> laravel::Result<laravel::http::Response> {
    let Json(input) = body.map_err(|_| invalid("body", "Invalid Mini App request body."))?;
    let result = async {
        let workspace = input
            .workspace_id
            .as_deref()
            .ok_or_else(|| invalid("workspace_id", "Supply the workspace ID."))?;
        let session = session(&settings, workspace, &input.init_data).await?;
        context_resource(&session).await
    }
    .await;
    legacy(result)
}

/// Read an available panel using the original route and placement keys.
pub(crate) async fn legacy_panel(
    settings: Inject<TelegramSettings>,
    body: Result<Json<LegacyRequest>, JsonRejection>,
) -> laravel::Result<laravel::http::Response> {
    let Json(input) = body.map_err(|_| invalid("body", "Invalid Mini App request body."))?;
    let result = async {
        let workspace = input
            .workspace_id
            .as_deref()
            .ok_or_else(|| invalid("workspace_id", "Supply the workspace ID."))?;
        let session = session(&settings, workspace, &input.init_data).await?;
        let result =
            panel_resource(&session, input.panel.as_deref(), input.target_id.as_deref()).await?;
        Ok(json!({"panel": input.panel, "data": result}))
    }
    .await;
    legacy(result)
}

/// Run the common governed approval or recovery operations from older WebViews.
pub(crate) async fn legacy_action(
    settings: Inject<TelegramSettings>,
    body: Result<Json<LegacyRequest>, JsonRejection>,
) -> laravel::Result<laravel::http::Response> {
    use crate::domains::{
        telegram::operations,
        work::approvals::{self, ExceptionScope, Responder},
    };
    let Json(input) = body.map_err(|_| invalid("body", "Invalid Mini App request body."))?;
    let result = async {
        let workspace = input
            .workspace_id
            .as_deref()
            .ok_or_else(|| invalid("workspace_id", "Supply the workspace ID."))?;
        let session = session(&settings, workspace, &input.init_data).await?;
        operations::require(&session.workspace, &session.human, "workspace.write")?;
        let action = input
            .action
            .as_deref()
            .ok_or_else(|| invalid("action", "Supply a Telegram action."))?;
        let scope = session.workspace.scope();
        let data = match action {
            "approve_approval" | "reject_approval" => {
                let id = input
                    .approval_id
                    .as_deref()
                    .ok_or_else(|| invalid("approval_id", "Supply the approval ID."))?;
                let resolution = approvals::resolve(
                    &session.workspace,
                    Responder::TelegramHuman(&session.human),
                    id,
                    if action == "approve_approval" {
                        "approved"
                    } else {
                        "rejected"
                    },
                    ExceptionScope::Once,
                )
                .await?;
                json!({"approval":mini_app::approvals(&session, Some(&resolution.row.id)).await?})
            }
            "replay_telegram_receipt" | "retry_telegram_delivery" => {
                operations::require(&session.workspace, &session.human, "settings.update")?;
                let receipt = action == "replay_telegram_receipt";
                let id = if receipt {
                    input.receipt_id
                } else {
                    input.delivery_id
                }
                .and_then(|id| Uuid::parse_str(&id).ok())
                .ok_or_else(|| laravel::abort(404))?;
                if receipt {
                    operations::replay(scope, &session.connection.id, id).await?;
                } else {
                    operations::retry(scope, &session.connection.id, id).await?;
                }
                json!({"status":"queued"})
            }
            _ => return Err(invalid("action", "This Telegram action is unavailable.")),
        };
        Ok(json!({"action":action,"data":data}))
    }
    .await;
    legacy(result)
}

fn legacy(result: laravel::Result<Value>) -> laravel::Result<laravel::http::Response> {
    use laravel::http::{Json as LaravelJson, Response, StatusCode};
    match result {
        Ok(mut body) => {
            body["ok"] = Value::Bool(true);
            Ok(Response::new(LaravelJson(body)))
        }
        Err(error) if matches!(error.status().as_u16(), 401 | 403 | 404 | 409) => {
            let code = match error.status() {
                StatusCode::UNAUTHORIZED => "invalid_init_data",
                StatusCode::FORBIDDEN => "forbidden",
                StatusCode::NOT_FOUND => "not_found",
                _ => "conflict",
            };
            Ok(Response::new((
                error.status(),
                LaravelJson(json!({"ok":false, "error":code})),
            )))
        }
        Err(error) => Err(error),
    }
}
