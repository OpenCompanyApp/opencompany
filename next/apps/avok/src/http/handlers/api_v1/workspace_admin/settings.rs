//! Workspace settings and authorized storage connection metadata.

use laravel::{
    Result,
    container::Inject,
    crypt::Encrypter,
    http::{Json, Request},
};
use serde_json::{Value, json};

use super::{Path, authorize, object};
use crate::{
    domains::workspace_admin::settings::SettingsDefaults,
    http::auth::{AuthorizedWorkspace, Principal},
    models::workspace_admin::settings,
};

/// Read the merged overrides and deployment defaults.
pub(crate) async fn settings(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    defaults: Inject<SettingsDefaults>,
) -> Result<Json<Value>> {
    authorize(&workspace, &principal, "settings.read").await?;
    Ok(Json(defaults.read(workspace.scope()).await?))
}

/// Apply one validated patch as a serialized, workspace-local transition.
pub(crate) async fn update_settings(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    defaults: Inject<SettingsDefaults>,
    request: Request,
) -> Result<Json<Value>> {
    let patch = object(&request)?;
    defaults.validate(&patch)?;
    authorize(&workspace, &principal, "settings.update").await?;
    let scope = workspace.scope();
    scope
        .serialize(async || {
            settings::patch(scope, patch).await?;
            Ok(Json(defaults.read(scope).await?))
        })
        .await
}

/// Authorize before decrypting. Keep credential values and unsafe legacy
/// endpoint components out of the public representation.
pub(crate) async fn disk_configuration(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<Json<Value>> {
    let id = path
        .0
        .get("disk")
        .cloned()
        .ok_or_else(|| laravel::abort(404))?;
    let disk = settings::disk(workspace.scope(), id).await?;
    authorize(&workspace, &principal, "settings.read").await?;
    let config: Value = match disk.config {
        None => Value::Null,
        Some(ciphertext) => {
            let encrypter = Encrypter::from_config(&laravel::config().app)?;
            let plain = encrypter.decrypt_string(&ciphertext).map_err(|_| {
                laravel::Error::msg("The disk configuration could not be decrypted.")
            })?;
            serde_json::from_str(&plain)
                .map_err(|_| laravel::Error::msg("The disk configuration is invalid."))?
        }
    };
    let text = |key: &str| match &config[key] {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(if *value { "1".into() } else { String::new() }),
        _ => None,
    };
    let present = |key| text(key).is_some_and(|value| !value.is_empty() && value != "0");
    let endpoint = text("endpoint").filter(|endpoint| {
        url::Url::parse(endpoint).is_ok_and(|url| {
            url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && !endpoint.split_once("://").is_some_and(|(_, rest)| {
                    rest.split('/')
                        .next()
                        .is_some_and(|host| host.contains('@'))
                })
        })
    });
    Ok(Json(json!({
        "region":text("region"), "bucket":text("bucket"), "endpoint":endpoint,
        "host":text("host"), "port":text("port"), "username":text("username"), "root":text("root"),
        "has_key":present("key"), "has_secret":present("secret"), "has_password":present("password"),
    })))
}

/// Only a separately authorized platform operator receives installation-wide logs.
pub(crate) async fn diagnostics(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    defaults: Inject<SettingsDefaults>,
) -> Result<Json<Value>> {
    use crate::{
        domains::workspace_admin as admin,
        models::{global_tables, workspace_admin::operations},
    };
    use opencompany_authz::facts::Actor;

    authorize(&workspace, &principal, "settings.read").await?;
    let mut facts = workspace.facts().clone();
    if let Some(Actor::Human(human)) = facts.actors.get_mut(principal.id()) {
        human.platform_operator = global_tables::account(principal.id())
            .await?
            .and_then(|account| account.email)
            .is_some_and(|email| defaults.is_operator(email.trim()));
    }
    // A tenant admin can read diagnostics using a scoped token, but the
    // installation log is available only through the operator's browser session.
    let platform = matches!(
        principal.authentication(),
        crate::http::auth::Authentication::Session
    ) && admin::decide(
        &workspace,
        &principal,
        "settings.diagnostics.platform",
        &facts,
    )
    .await?
    .effect
        == opencompany_authz::Effect::Allow;
    let mut result = operations::diagnostics(workspace.scope()).await?;
    result["logs_scope"] = json!(if platform { "platform" } else { "hidden" });
    result["logs"] = if platform {
        json!(tokio::task::spawn_blocking(admin::operations::recent_logs).await?)
    } else {
        json!([])
    };
    Ok(Json(result))
}

/// Authorize the named operation separately on every request and replay.
pub(crate) async fn command(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<(laravel::http::StatusCode, Json<Value>)> {
    use crate::{
        domains::workspace_admin::operations,
        http::{
            api_v1::{ErrorCode, ErrorEnvelope},
            handlers::api_v1::replay,
        },
    };

    let name = path
        .0
        .get("command")
        .filter(|name| !name.contains('_'))
        .ok_or_else(|| laravel::abort(404))?;
    let action = operations::command_action(name).ok_or_else(|| laravel::abort(404))?;
    authorize(&workspace, &principal, &action).await?;
    let scope = workspace.scope();
    replay::command(scope, principal.id(), &request, &Value::Null, || {
        Box::pin(async {
            scope
                .serialize(async || {
                    let (status, message) =
                        operations::execute(&workspace, &principal, &action).await?;
                    let body = if status.is_success() {
                        json!({"message":message})
                    } else {
                        serde_json::to_value(ErrorEnvelope::new(
                            ErrorCode::ValidationFailed,
                            message,
                        ))?
                    };
                    Ok((status, Json(body)))
                })
                .await
        })
    })
    .await
}
