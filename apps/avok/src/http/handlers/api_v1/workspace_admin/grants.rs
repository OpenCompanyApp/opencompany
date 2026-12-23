//! Manage exact-match policy exceptions without exposing other agents' grants.

use laravel::{
    Result,
    http::{Json, Request, StatusCode},
    time::Timestamp,
    validation::InvalidInput,
};
use opencompany_authz::facts::{Resource, ResourceKind};
use serde_json::{Value, json};

use super::{Path, authorize, cursor, object, paged, uuid};
use crate::{
    domains::workspace_admin as admin,
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
        handlers::api_v1::replay,
    },
    models::{
        agents::Agent,
        workspace_admin::grants::{self, GrantInput, PolicyGrant},
    },
};

fn agent_id(path: &Path) -> Result<&str> {
    path.0
        .get("agent")
        .map(String::as_str)
        .ok_or_else(|| laravel::abort(404))
}

/// Check agent policy using the real manager and owning workspace.
async fn authorize_write(workspace: &AuthorizedWorkspace, principal: &Principal, agent: &Agent) -> Result<()> {
    let mut facts = workspace.facts().clone();
    facts.resource = Some(Resource {
        id: agent.id.clone(),
        workspace_id: Some(agent.workspace_id.to_string()),
        kind: ResourceKind::Agent {
            manager_id: agent.manager_id.clone(),
        },
    });
    admin::authorize(workspace, principal, "agent.update_grants", &facts).await
}

/// Return reverse ID order within a single agent.
pub(crate) async fn grants(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Json<CursorPage<PolicyGrant>>> {
    let agent = grants::agent(workspace.scope(), agent_id(&path)?).await?;
    authorize(&workspace, &principal, "settings.read").await?;
    let (page, _) = cursor(&request)?;
    let mut page = grants::list(
        workspace.scope(),
        &agent.id,
        page.validated_limit()?,
        page.cursor.as_deref(),
    )
    .await?;
    let data = std::mem::take(&mut page.data);
    Ok(paged(page, data))
}

/// Read a scoped grant, retaining history after revocation.
pub(crate) async fn grant(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<Json<PolicyGrant>> {
    let agent = grants::agent(workspace.scope(), agent_id(&path)?).await?;
    let grant = grants::grant_for_agent(workspace.scope(), &agent.id, uuid(&path, "grant")?).await?;
    authorize(&workspace, &principal, "settings.read").await?;
    Ok(Json(grant))
}

/// Validate the discriminated scope and its required reference together.
fn input(request: &Request) -> Result<GrantInput> {
    let body = object(request)?;
    let mut errors = InvalidInput::new();
    let tool = body
        .get("tool_slug")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if tool.is_empty() || tool.contains('*') || tool.chars().count() > 200 {
        errors.add("tool_slug", "Enter an exact tool slug.");
    }
    let scope = body.get("scope").and_then(Value::as_str).unwrap_or_default();
    if !matches!(scope, "once" | "run" | "task" | "until" | "always") {
        errors.add("scope", "Choose a grant scope.");
    }
    let mut parameter = |key, expected, valid: &dyn Fn(&str) -> bool| {
        let value = body.get(key).filter(|value| !value.is_null());
        if scope == expected {
            if let Some(value) = value.and_then(Value::as_str).filter(|value| valid(value)) {
                return Some(value);
            }
            errors.add(key, "Enter a valid reference for this grant scope.");
        } else if value.is_some() {
            errors.add(key, "This field is unavailable for the selected scope.");
        }
        None
    };
    let uuid = |value: &str| laravel::str::Uuid::parse_str(value).is_ok();
    let run_id = parameter("run_id", "run", &uuid).and_then(|value| value.parse().ok());
    let task_id = parameter("task_id", "task", &uuid).and_then(|value| value.parse().ok());
    let expires_at = parameter("expires_at", "until", &|value| {
        value
            .parse::<Timestamp>()
            .is_ok_and(|at| at > laravel::now().timestamp())
    })
    .and_then(|value| value.parse().ok());
    let reason = match body.get("reason") {
        None | Some(Value::Null) => None,
        Some(Value::String(reason)) if reason.chars().count() <= 500 => Some(reason.clone()),
        _ => {
            errors.add("reason", "Enter a reason of up to 500 characters.");
            None
        }
    };
    if !errors.is_empty() {
        return Err(errors.into());
    }
    Ok(GrantInput {
        tool_slug: tool.into(),
        scope: scope.into(),
        run_id,
        task_id,
        expires_at,
        reason,
    })
}

/// Authorize before replay and commit the exact grant and security change together.
pub(crate) async fn issue_grant(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<(StatusCode, Json<Value>)> {
    let scope = workspace.scope();
    let agent = grants::agent(scope, agent_id(&path)?).await?;
    let input = input(&request)?;
    authorize_write(&workspace, &principal, &agent).await?;
    grants::check_references(scope, &agent.id, &input).await?;
    let body = json!({"tool_slug":input.tool_slug, "scope":input.scope, "run_id":input.run_id,
        "task_id":input.task_id, "expires_at":input.expires_at, "reason":input.reason});
    replay::command(scope, principal.id(), &request, &body, || {
        Box::pin(async {
            scope
                .serialize(async || {
                    let grant = grants::issue(scope, &agent.id, principal.id(), input).await?;
                    admin::change(
                        &workspace,
                        &principal,
                        "policy_grant.issue",
                        "policy_grant",
                        &grant.id.to_string(),
                        json!({"agent_id":agent.id,"tool_slug":grant.tool_slug,"scope":grant.scope}),
                    )
                    .await?;
                    Ok((StatusCode::CREATED, Json(serde_json::to_value(grant)?)))
                })
                .await
        })
    })
    .await
}

/// Repeated revocations preserve the first timestamp and one audit entry.
pub(crate) async fn revoke_grant(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<StatusCode> {
    let scope = workspace.scope();
    let agent = grants::agent(scope, agent_id(&path)?).await?;
    let id = uuid(&path, "grant")?;
    grants::grant_for_agent(scope, &agent.id, id).await?;
    authorize_write(&workspace, &principal, &agent).await?;
    scope
        .serialize(async || {
            if grants::revoke(scope, &agent.id, id).await? {
                admin::change(
                    &workspace,
                    &principal,
                    "policy_grant.revoke",
                    "policy_grant",
                    &id.to_string(),
                    Value::Null,
                )
                .await?;
            }
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}
