//! Authorize an explicitly named tenant before issuing a scoped query handle.

use std::collections::BTreeMap;

use axum::{
    extract::FromRequestParts,
    http::{Method, request::Parts},
};
use laravel::{
    http::StatusCode,
    routing::{CurrentRoute, Params},
    str::Uuid,
};
use opencompany_authz::{
    Effect, Facts, Request,
    facts::{Actor, Human, Resource, ResourceKind},
    policy::Role,
};

use super::{AuthorizationLedger, Identity, Principal};
use crate::{
    http::api_v1::{ApiError, ErrorCode, ErrorEnvelope},
    models::{global_tables, workspace_scope::WorkspaceScope},
    routes::api_v1::viewer_allowed,
};

/// A workspace authorized for the current request method. Further resource
/// checks still use the authorization engine with resource-specific facts.
#[derive(Debug)]
pub struct AuthorizedWorkspace {
    scope: WorkspaceScope,
    role: Option<Role>,
    facts: Facts,
}

impl AuthorizedWorkspace {
    /// The only workspace ID this request may pass to tenant repositories.
    pub fn scope(&self) -> &WorkspaceScope {
        &self.scope
    }

    /// Effective role for the human caller. Ownership derives from the workspace.
    pub fn role(&self) -> Option<Role> {
        self.role
    }

    /// Workspace and actor facts that area policies may extend with scoped resources.
    pub fn facts(&self) -> &Facts {
        &self.facts
    }
    /// Authorize workspace read explicitly for safe operations that use POST
    /// on the wire, such as updating the caller's own realtime subscriptions.
    /// The caller still applies the route's usual session and CSRF middleware.
    pub async fn read(principal: &Principal, id: Uuid) -> laravel::Result<Self> {
        let Identity::Human(actor_id) = principal.identity() else {
            return Err(not_found());
        };

        principal.require_workspace(id)?;
        let authorized = Self::read_for_human(actor_id, id).await?;
        principal.require_scope("workspace.read")?;
        Ok(authorized)
    }

    /// Recheck workspace visibility for the human bound to a verified signed
    /// URL. The caller must validate expiry and signature before passing the
    /// signed subject here, and still enforce the resource policy afterward.
    pub async fn read_for_human(actor_id: &str, id: Uuid) -> laravel::Result<Self> {
        // Preserve the visibility boundary before evaluating action rules.
        let (workspace, member_role) = global_tables::workspace_facts(actor_id, id)
            .await?
            .ok_or_else(not_found)?;
        let role = if workspace.owner_id.as_deref() == Some(actor_id) {
            Some(Role::Owner)
        } else {
            Role::from_member(member_role)
        };
        let resource = Resource {
            id: workspace.id.clone(),
            workspace_id: Some(workspace.id.clone()),
            kind: ResourceKind::Workspace,
        };
        let facts = Facts {
            now: None,
            workspace,
            actors: BTreeMap::from([(
                actor_id.to_owned(),
                Actor::Human(Human {
                    workspace_role: Some(member_role),
                    ..Human::default()
                }),
            )]),
            resource: Some(resource),
            context: Default::default(),
        };

        let authorized = Self {
            scope: WorkspaceScope::new(id),
            role,
            facts,
        };
        authorized.authorize(actor_id, "workspace.read")?;
        Ok(authorized)
    }

    /// Check a workspace action against the snapshot assembled for this request.
    fn authorize(&self, actor_id: &str, action: &str) -> laravel::Result<()> {
        authorize(
            &Request {
                actor: Some(actor_id.into()),
                workspace: Some(self.facts.workspace.id.clone()),
                action: action.into(),
                ..Request::default()
            },
            &self.facts,
        )
    }
}

impl<S: Send + Sync> FromRequestParts<S> for AuthorizedWorkspace {
    type Rejection = laravel::Error;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> laravel::Result<Self> {
        let principal = Principal::from_request_parts(parts, state).await?;
        // Decode the named parameter so extracting a child resource cannot
        // change the tenant, even when the route has multiple parameters.
        let Params(params) = Params::<BTreeMap<String, String>>::from_request_parts(parts, state)
            .await
            .map_err(|_| not_found())?;
        let id = params
            .get("workspace")
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(not_found)?;

        let authorized = Self::read(&principal, id).await?;
        // Check membership and the read scope before considering any
        // route-level exemption from workspace.write.
        if !matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS)
            && !viewer_allowed(&parts.method, parts.extensions.get::<CurrentRoute>())
        {
            principal.require_scope("workspace.write")?;
            let request = Request {
                actor: Some(principal.id().into()),
                workspace: Some(id.to_string()),
                action: "workspace.write".into(),
                ..Request::default()
            };
            let decision = opencompany_authz::decide(&request, &authorized.facts);
            AuthorizationLedger::workspace_decision(
                authorized.scope(),
                &principal,
                &request.action,
                &decision,
            )
            .await?;
            enforce(decision)?;
        }
        Ok(authorized)
    }
}

/// A visible resource preserves the engine's reason when access is denied.
fn authorize(request: &Request, facts: &Facts) -> laravel::Result<()> {
    enforce(opencompany_authz::decide(request, facts))
}

fn enforce(decision: opencompany_authz::Decision) -> laravel::Result<()> {
    if decision.effect == Effect::Allow {
        return Ok(());
    }

    Err(ApiError {
        status: StatusCode::FORBIDDEN,
        body: ErrorEnvelope::new(
            ErrorCode::AuthorizationReason(decision.reason_code.into()),
            decision.reason,
        ),
    }
    .into_laravel_error())
}

/// Missing and inaccessible workspaces have the same response.
fn not_found() -> laravel::Error {
    ApiError {
        status: StatusCode::NOT_FOUND,
        body: ErrorEnvelope::new(ErrorCode::NotFound, "Not found."),
    }
    .into_laravel_error()
}
