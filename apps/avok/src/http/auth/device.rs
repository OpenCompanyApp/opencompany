//! Device authorization service. HTTP status and polling errors will be wired
//! when the API publishes the device-code, approval and token operations.

use laravel::str::Uuid;

use super::{
    AuthorizedWorkspace, Principal,
    tokens::{self, IssuedToken, NewToken},
};
use crate::models::global_tables;

/// Codes disclosed to the requesting CLI once. The durable store keeps digests.
pub struct DeviceGrant {
    pub device_code: String,
    pub user_code: String,
    pub expires_in: u32,
    pub interval: u32,
}

/// RFC 8628 polling outcomes for a future HTTP adapter.
pub enum DevicePoll {
    Pending,
    SlowDown,
    Denied,
    Expired,
    Issued(IssuedToken),
}

/// Create one-time device grants and exchange approved grants for personal tokens.
pub struct DeviceAuthorization;

impl DeviceAuthorization {
    /// Start a grant for one installation workspace. Its requested scopes
    /// are checked against the approving human's current role on approval
    /// and on exchange. The future ingress route also needs an IP rate limit.
    pub async fn begin(workspace: Uuid, scopes: &[String]) -> laravel::Result<DeviceGrant> {
        if scopes.is_empty() || scopes.len() > 32 || scopes.iter().any(|scope| scope.len() > 64) {
            return Err(laravel::abort(422));
        }
        let (device_code, device_hash) = tokens::create_secret("oc_dev_")?;
        let user_code = laravel_core::str::try_random(12)?.to_ascii_uppercase();
        global_tables::save_device_grant(
            workspace,
            &device_hash,
            &tokens::digest(&user_code),
            scopes,
        )
        .await?;
        Ok(DeviceGrant {
            device_code,
            user_code,
            expires_in: 600,
            interval: 5,
        })
    }

    /// Approve exactly the code and workspace shown to the signed-in human.
    pub async fn approve(
        principal: &Principal,
        workspace: Uuid,
        code: &str,
    ) -> laravel::Result<bool> {
        let user = tokens::human_session(principal)?;
        let workspace = AuthorizedWorkspace::read(principal, workspace).await?;
        let hash = tokens::digest(&code.trim().to_ascii_uppercase());
        global_tables::approve_device_grant(&workspace, user, &hash).await
    }

    /// Deny one pending grant from the workspace's signed-in human flow.
    pub async fn deny(principal: &Principal, workspace: Uuid, code: &str) -> laravel::Result<bool> {
        tokens::human_session(principal)?;
        let workspace = AuthorizedWorkspace::read(principal, workspace).await?;
        let hash = tokens::digest(&code.trim().to_ascii_uppercase());
        global_tables::deny_device_grant(workspace.scope(), &hash).await
    }

    /// Poll the original high-entropy device code. The durable transaction
    /// handles interval enforcement and single-use exchange together.
    pub async fn poll(device_code: &str) -> laravel::Result<DevicePoll> {
        if device_code.len() != 55 || !device_code.starts_with("oc_dev_") {
            return Ok(DevicePoll::Expired);
        }
        let (secret, hash) = tokens::create_secret("oc_pat_")?;
        global_tables::exchange_device_grant(&tokens::digest(device_code), secret, hash).await
    }
}

/// Construct the grant's new credential only after validating the exact
/// human and workspace which authorized the grant.
pub(crate) async fn issue_grant_token(
    workspace: Uuid,
    user: &str,
    scopes: &[String],
    hash: &str,
) -> laravel::Result<super::tokens::TokenMetadata> {
    let workspace_access = AuthorizedWorkspace::read_for_human(user, workspace).await?;
    tokens::validate_personal_scopes(&workspace_access, scopes)?;
    global_tables::save_token(NewToken {
        id: laravel::str::uuid(),
        workspace,
        user_id: Some(user),
        host_id: None,
        name: "CLI device",
        kind: "personal",
        hash,
        scopes,
        lifetime_seconds: 30 * 24 * 3600,
    })
    .await
}
