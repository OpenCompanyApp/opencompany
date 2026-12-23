//! Device sign-in (RFC 8628) for apps without a browser session, such as the
//! desktop app and the `oc` command.
//!
//! The app polls with a long device code and shows the person a short user code.
//! The person approves that code in their own browser session and chooses the
//! workspace. The store keeps digests only, so neither code can be read back.

use laravel::str::Uuid;
use serde::Serialize;
use serde_json::json;

use super::{
    AuthorizedWorkspace, Principal,
    tokens::{self, IssuedToken, NewToken},
};
use crate::{
    domains::workspace_admin,
    models::{
        account,
        global_tables::{self, NewDeviceGrant, WorkspaceSummary},
    },
};

const DEVICE_PREFIX: &str = "oc_dev_";
/// Consonants only, as RFC 8628 suggests: nothing to mix up with a digit, and
/// no words. Eight of them give 2.5e10 codes, which the rate limit on each
/// person and network puts out of reach within a code's ten minutes.
const USER_CODE_ALPHABET: &str = "BCDFGHJKLMNPQRSTVWXZ";
const USER_CODE_LENGTH: usize = 8;
const CODE_LIFETIME_SECONDS: i64 = 600;
const POLL_INTERVAL_SECONDS: i32 = 5;
/// Lifetime of the personal token a device receives.
pub(crate) const TOKEN_LIFETIME_SECONDS: i64 = 30 * 24 * 3600;

/// Codes disclosed to the requesting app once.
pub(crate) struct DeviceGrant {
    pub device_code: String,
    pub user_code: String,
    pub expires_in: i64,
    pub interval: i32,
}

/// What the approval page shows. The device chose its own name.
#[derive(Serialize)]
pub(crate) struct PendingDevice {
    /// Becomes the ID of the device's token. The page has no use for it.
    #[serde(skip)]
    pub id: Uuid,
    pub device_name: String,
    pub scopes: Vec<String>,
    pub expires_at: String,
}

/// RFC 8628 polling outcomes.
pub(crate) enum DevicePoll {
    Pending,
    SlowDown,
    Denied,
    Expired,
    Issued(Box<IssuedDevice>),
}

/// The device's token and the workspace its approver chose.
pub(crate) struct IssuedDevice {
    pub token: IssuedToken,
    pub workspace: WorkspaceSummary,
}

/// The person's answer to one pending device.
#[derive(Clone, Copy)]
pub(crate) enum Answer {
    Approve,
    Deny,
}

/// Create one-time device grants and exchange approved grants for personal tokens.
pub(crate) struct DeviceAuthorization;

impl DeviceAuthorization {
    /// Start a grant. The caller has validated the name and the scopes, and
    /// limits how often a network can start one. What the scopes are worth is
    /// decided by the approver's role, on approval and again on exchange.
    pub async fn begin(device_name: &str, scopes: &[String]) -> laravel::Result<DeviceGrant> {
        let (device_code, device_hash) = tokens::create_secret(DEVICE_PREFIX)?;
        let mut user_code = create_user_code()?;
        global_tables::save_device_grant(NewDeviceGrant {
            id: laravel::str::uuid(),
            device_hash: &device_hash,
            user_code_hash: &user_code_digest(&user_code),
            device_name,
            scopes,
            lifetime_seconds: CODE_LIFETIME_SECONDS,
            poll_interval: POLL_INTERVAL_SECONDS,
        })
        .await?;
        user_code.insert(USER_CODE_LENGTH / 2, '-');
        Ok(DeviceGrant {
            device_code,
            user_code,
            expires_in: CODE_LIFETIME_SECONDS,
            interval: POLL_INTERVAL_SECONDS,
        })
    }

    /// Describe a pending code to a signed-in human. Unknown, answered and
    /// expired codes all give `None`.
    pub async fn pending(
        principal: &Principal,
        code: &str,
    ) -> laravel::Result<Option<PendingDevice>> {
        tokens::human_session(principal)?;
        global_tables::pending_device_grant(&user_code_digest(code)).await
    }

    /// Record a signed-in human's answer together with its audit entry. Return
    /// false for an unknown, answered or expired code. An approval that exceeds
    /// the person's role fails and leaves the code pending.
    pub async fn answer(
        principal: &Principal,
        workspace: &AuthorizedWorkspace,
        code: &str,
        answer: Answer,
    ) -> laravel::Result<bool> {
        let user = tokens::human_session(principal)?;
        let hash = user_code_digest(code);
        account::transaction(async || {
            let approver = match answer {
                Answer::Approve => Some((workspace.scope(), user)),
                Answer::Deny => None,
            };
            let Some(device) = global_tables::answer_device_grant(&hash, approver).await? else {
                return Ok(false);
            };
            let action = match answer {
                Answer::Approve => {
                    // A failure here undoes the approval above.
                    tokens::validate_personal_scopes(workspace, &device.scopes)?;
                    "device_sign_in.approve"
                }
                Answer::Deny => "device_sign_in.deny",
            };
            workspace_admin::change(
                workspace,
                principal,
                action,
                "personal_access_token",
                &device.id.to_string(),
                json!({"device_name": device.device_name, "scopes": device.scopes}),
            )
            .await?;
            Ok(true)
        })
        .await
    }

    /// Poll with the original device code. One transaction enforces the
    /// interval and makes the exchange single-use.
    pub async fn poll(device_code: &str) -> laravel::Result<DevicePoll> {
        let (secret, hash) = tokens::create_secret(tokens::PERSONAL_PREFIX)?;
        global_tables::exchange_device_grant(&tokens::digest(device_code), secret, hash).await
    }
}

/// Draw a user code from the framework's random letters and digits, keeping
/// only the alphabet's. Every remaining letter stays equally likely.
fn create_user_code() -> laravel::Result<String> {
    let mut code = String::with_capacity(USER_CODE_LENGTH + 1);
    while code.len() < USER_CODE_LENGTH {
        let missing = USER_CODE_LENGTH - code.len();
        let random = laravel_core::str::try_random(64)?;
        code.extend(
            random
                .chars()
                .filter(|letter| USER_CODE_ALPHABET.contains(*letter))
                .take(missing),
        );
    }
    Ok(code)
}

/// Digest a code as a person may type it, in any case and with any separators.
fn user_code_digest(code: &str) -> String {
    let letters: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|letter| letter.to_ascii_uppercase())
        .collect();
    tokens::digest(&letters)
}

/// An approved grant whose device code was just presented.
pub(crate) struct ApprovedDevice {
    pub id: Uuid,
    pub workspace: Uuid,
    pub user: String,
    pub name: String,
    pub scopes: Vec<String>,
}

/// Store the device's token under the grant's ID, after checking that the
/// approver still has the workspace and every requested right. Return `None`
/// when they lost either one since the approval.
pub(crate) async fn issue_grant_token(
    device: &ApprovedDevice,
    hash: &str,
) -> laravel::Result<Option<(tokens::TokenMetadata, WorkspaceSummary)>> {
    let access = AuthorizedWorkspace::read_for_human(&device.user, device.workspace)
        .await
        .and_then(|access| {
            tokens::validate_personal_scopes(&access, &device.scopes)?;
            Ok(access)
        });
    let access = match access {
        Ok(access) => access,
        Err(error) if matches!(error.status().as_u16(), 403 | 404) => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = global_tables::save_token(NewToken {
        id: device.id,
        workspace: device.workspace,
        user_id: Some(&device.user),
        host_id: None,
        name: &device.name,
        kind: "personal",
        hash,
        scopes: &device.scopes,
        lifetime_seconds: TOKEN_LIFETIME_SECONDS,
    })
    .await?;
    let (workspace, _) = global_tables::workspace_details(access.scope()).await?;
    Ok(Some((metadata, workspace)))
}
