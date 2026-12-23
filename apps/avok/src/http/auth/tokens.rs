//! Issue, resolve and manage narrowly scoped credentials for CLI and host clients.

use laravel::{http::StatusCode, str::Uuid};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{Authentication, AuthorizedWorkspace, Identity, Principal};
use crate::{
    http::api_v1::{ErrorCode, problem},
    models::global_tables,
};

pub(super) const PERSONAL_PREFIX: &str = "oc_pat_";
const HOST_PREFIX: &str = "oc_host_";
const SECRET_LENGTH: usize = 48;
const HOST_CAPABILITIES: &[&str] = &[
    "computer",
    "local_mcp_bridge",
    "vfs_projection",
    "event_source",
];

/// Credential metadata returned by management operations. No digest is exposed.
#[derive(Clone, Debug, Serialize)]
pub struct TokenMetadata {
    pub id: Uuid,
    pub name: String,
    pub scopes: Vec<String>,
    pub expires_at: String,
    pub revoked_at: Option<String>,
}

/// The one-time issue result. Expose the secret only over the issuing response.
pub struct IssuedToken {
    pub metadata: TokenMetadata,
    pub secret: String,
}

/// Authorization read from the credential table after exact digest lookup.
#[derive(laravel::db::FromRow)]
pub(crate) struct TokenRecord {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub user_id: Option<String>,
    pub host_id: Option<Uuid>,
    pub kind: String,
    pub scopes: String,
}

/// Parameters already checked by the token service, used by persistence.
pub(crate) struct NewToken<'a> {
    pub id: Uuid,
    pub workspace: Uuid,
    pub user_id: Option<&'a str>,
    pub host_id: Option<Uuid>,
    pub name: &'a str,
    pub kind: &'static str,
    pub hash: &'a str,
    pub scopes: &'a [String],
    pub lifetime_seconds: i64,
}

/// Personal credentials act as their human. The token can narrow their
/// membership rights and never grants another tenant or an elevated role.
pub struct Tokens;

impl Tokens {
    /// Issue a personal credential only from a human browser session.
    pub async fn issue_personal(
        principal: &Principal,
        workspace: &AuthorizedWorkspace,
        name: &str,
        scopes: &[String],
        lifetime_seconds: i64,
    ) -> laravel::Result<IssuedToken> {
        let user = human_session(principal)?;
        let workspace_id = workspace.scope().id();
        let workspace = AuthorizedWorkspace::read(principal, workspace_id).await?;
        validate_personal_scopes(&workspace, scopes)?;
        let (secret, hash) = create_secret(PERSONAL_PREFIX)?;
        let metadata = global_tables::save_token(NewToken {
            id: laravel::str::uuid(),
            workspace: workspace_id,
            user_id: Some(user),
            host_id: None,
            name,
            kind: "personal",
            hash: &hash,
            scopes,
            lifetime_seconds,
        })
        .await?;
        Ok(IssuedToken { metadata, secret })
    }

    /// List this human's credentials within the selected workspace.
    pub async fn list_personal(
        principal: &Principal,
        workspace: &AuthorizedWorkspace,
    ) -> laravel::Result<Vec<TokenMetadata>> {
        let user = human_session(principal)?;
        AuthorizedWorkspace::read(principal, workspace.scope().id()).await?;
        global_tables::list_personal_tokens(workspace.scope(), user).await
    }

    /// Revoke one token through the current human's workspace membership.
    pub async fn revoke_personal(
        principal: &Principal,
        workspace: &AuthorizedWorkspace,
        token_id: Uuid,
    ) -> laravel::Result<bool> {
        let user = human_session(principal)?;
        AuthorizedWorkspace::read(principal, workspace.scope().id()).await?;
        global_tables::revoke_personal_token(workspace.scope(), user, token_id).await
    }

    /// Store the first credential for an approved host's capability set.
    /// The caller must pass the result of the host approval workflow.
    pub async fn issue_host(
        approval: &ApprovedHost,
        name: &str,
        lifetime_seconds: i64,
    ) -> laravel::Result<IssuedToken> {
        let (secret, hash) = create_secret(HOST_PREFIX)?;
        let metadata =
            global_tables::save_token(approval.new_token(name, &hash, lifetime_seconds)).await?;
        Ok(IssuedToken { metadata, secret })
    }

    /// Revoke all credentials for the selected approved host. The host
    /// management caller must authorize the kill switch in its workspace.
    pub async fn revoke_host(approval: &ApprovedHost) -> laravel::Result<u64> {
        global_tables::revoke_host_tokens(approval.workspace, approval.host).await
    }

    /// Rotate the exact authenticated host credential. The old ID and digest
    /// cease to resolve in the same transaction that stores the new credential.
    pub async fn rotate_host(
        host: &Principal,
        name: &str,
        lifetime_seconds: i64,
    ) -> laravel::Result<IssuedToken> {
        let Authentication::HostToken { id, scopes } = host.authentication() else {
            return Err(laravel::abort(403));
        };
        let Some(workspace) = host.token_workspace() else {
            return Err(laravel::abort(403));
        };
        let host_id = Uuid::parse_str(host.id()).map_err(|_| laravel::abort(401))?;
        let token_id = Uuid::parse_str(id).map_err(|_| laravel::abort(401))?;
        let approval = ApprovedHost::from_approval(workspace, host_id, scopes.clone())?;
        let (secret, hash) = create_secret(HOST_PREFIX)?;
        let metadata = global_tables::rotate_host_token(
            token_id,
            approval.new_token(name, &hash, lifetime_seconds),
        )
        .await?;
        Ok(IssuedToken { metadata, secret })
    }
}

/// Workspace and capabilities granted by the connected-host approval workflow.
/// Only call from trusted server code after verifying the approval record.
pub struct ApprovedHost {
    workspace: Uuid,
    host: Uuid,
    capabilities: Vec<String>,
}

impl ApprovedHost {
    /// Bind an approved connected host to its workspace and exact capabilities.
    pub fn from_approval(
        workspace: Uuid,
        host: Uuid,
        capabilities: Vec<String>,
    ) -> laravel::Result<Self> {
        if capabilities.is_empty()
            || capabilities
                .iter()
                .any(|scope| !HOST_CAPABILITIES.contains(&scope.as_str()))
        {
            return Err(laravel::abort(422));
        }
        Ok(Self {
            workspace,
            host,
            capabilities,
        })
    }

    fn new_token<'a>(
        &'a self,
        name: &'a str,
        hash: &'a str,
        lifetime_seconds: i64,
    ) -> NewToken<'a> {
        NewToken {
            id: laravel::str::uuid(),
            workspace: self.workspace,
            user_id: None,
            host_id: Some(self.host),
            name,
            kind: "host",
            hash,
            scopes: &self.capabilities,
            lifetime_seconds,
        }
    }
}

/// The digest can be stored in PostgreSQL and retained in server-side refresh
/// state. Never store or log the incoming bearer secret.
pub(super) fn digest(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

/// Check the distinct wire prefix before looking up the secret hash.
pub(super) async fn resolve(secret: &str) -> laravel::Result<Option<(TokenRecord, String)>> {
    let (kind, raw) = if let Some(raw) = secret.strip_prefix(PERSONAL_PREFIX) {
        ("personal", raw)
    } else if let Some(raw) = secret.strip_prefix(HOST_PREFIX) {
        ("host", raw)
    } else {
        return Ok(None);
    };
    if raw.len() != SECRET_LENGTH || !raw.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return Ok(None);
    }
    let hash = digest(secret);
    Ok(global_tables::token_by_digest(&hash)
        .await?
        .filter(|entry| entry.kind == kind)
        .map(|entry| (entry, hash)))
}

pub(super) fn create_secret(prefix: &str) -> laravel::Result<(String, String)> {
    let secret = format!("{prefix}{}", laravel_core::str::try_random(SECRET_LENGTH)?);
    let hash = digest(&secret);
    Ok((secret, hash))
}

pub(super) fn human_session(principal: &Principal) -> laravel::Result<&str> {
    if principal.authentication() == &Authentication::Session
        && let Identity::Human(id) = principal.identity()
    {
        return Ok(id);
    }
    Err(problem(
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        "A human browser session is required.",
    ))
}

/// The workspace capability behind each scope a personal token can carry.
pub(crate) fn personal_scope(scope: &str) -> Option<opencompany_authz::policy::Capability> {
    use opencompany_authz::policy::Capability;
    match scope {
        "me.read" | "workspace.read" => Some(Capability::WorkspaceRead),
        "workspace.write" => Some(Capability::WorkspaceWrite),
        "audit.read" => Some(Capability::AuditRead),
        _ => None,
    }
}

/// Token issuers request only recognized capabilities of their effective role.
pub(crate) fn validate_personal_scopes(
    workspace: &AuthorizedWorkspace,
    scopes: &[String],
) -> laravel::Result<()> {
    use opencompany_authz::policy;
    let allowed = !scopes.is_empty()
        && scopes.len() <= 32
        && scopes.iter().all(|scope| {
            personal_scope(scope)
                .is_some_and(|capability| policy::has(workspace.role(), capability))
        });
    if allowed {
        Ok(())
    } else {
        Err(problem(
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            "The requested token scopes exceed your workspace access.",
        ))
    }
}
