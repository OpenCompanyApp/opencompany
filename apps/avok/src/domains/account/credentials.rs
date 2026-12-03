//! Issue once-visible personal credentials without retaining a replayable secret.

use laravel::{
    http::StatusCode,
    time::{Timestamp, ToSpan, tz::TimeZone},
};
use sha2::{Digest, Sha256};

use crate::{
    http::{
        api_v1::{ErrorCode, problem},
        auth::{
            AuthorizedWorkspace, Principal,
            tokens::{IssuedToken, Tokens},
        },
    },
    models::{account, api_replays},
};

/// Issue at most one credential per actor, workspace and request key for 24
/// hours. Token metadata and a redacted receipt commit in the same transaction.
/// A repeated key returns a conflict to preserve once-only disclosure.
pub(crate) async fn issue_personal(
    principal: &Principal,
    workspace: &AuthorizedWorkspace,
    request_key: &str,
    name: &str,
    scopes: &[String],
    lifetime: i64,
) -> laravel::Result<IssuedToken> {
    let scope = workspace.scope();
    let key = hash(&serde_json::to_vec(&(
        scope.id(),
        principal.id(),
        "issuePersonalAccessToken",
        request_key,
    ))?);
    account::transaction(async || {
        let conflict = || {
            problem(
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "This idempotency key is in use. A previously issued secret cannot be recovered.",
            )
        };
        let now = TimeZone::UTC.to_datetime(Timestamp::now());
        if !scope.claim_replay(&key).await?
            || api_replays::receipt(scope, &key, now).await?.is_some()
        {
            return Err(conflict());
        }

        let token = Tokens::issue_personal(principal, workspace, name, scopes, lifetime).await?;
        api_replays::store(
            scope,
            key,
            hash(&serde_json::to_vec(&(name, scopes, lifetime))?),
            409,
            serde_json::Value::Null,
            now.checked_add(24.hours())?,
        )
        .await?;
        Ok(token)
    })
    .await
}

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
