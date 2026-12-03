//! Repositories composing the runtime's Work records with tenant visibility.

use futures_util::future::BoxFuture;

use laravel::{db::Condition, model::Column, time::ToSpan};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{api_replays, global_tables, workspace_scope::WorkspaceScope};

pub(crate) mod activity;
pub(crate) mod approvals;
pub(crate) mod tasks;
pub(crate) mod usage;

/// Filter records by the results of the conversation authorization check.
fn visible<M>(channel: Column<M, Option<String>>, readable: &[String]) -> Condition {
    if readable.is_empty() {
        channel.is_null()
    } else {
        channel.is_null() | channel.is_in(readable.to_vec())
    }
}

/// Claim and commit a retryable mutation under the workspace's transaction
/// lock. The callback may only perform database work. The caller must renew
/// resource authorization before reading a receipt. Construct the boxed
/// operation only on a cache miss so transaction futures capture a small factory.
pub(crate) async fn replay<'a>(
    scope: &WorkspaceScope,
    actor: &str,
    operation: &str,
    key: &str,
    payload: &Value,
    status: u16,
    create: impl FnOnce() -> BoxFuture<'a, laravel::Result<Value>> + Send,
) -> laravel::Result<Value> {
    Ok(replay_response(scope, actor, operation, key, payload, || {
        let created = create();
        Box::pin(async move { Ok((status, created.await?)) })
    })
    .await?
    .1)
}

/// Replay a command whose successful outcome has more than one HTTP status.
pub(crate) async fn replay_response<'a>(
    scope: &WorkspaceScope,
    actor: &str,
    operation: &str,
    key: &str,
    payload: &Value,
    create: impl FnOnce() -> BoxFuture<'a, laravel::Result<(u16, Value)>> + Send,
) -> laravel::Result<(u16, Value)> {
    let identity = serde_json::to_vec(&(scope.id(), actor, operation, key))?;
    let id = hex::encode(Sha256::digest(identity));
    let mut payload = payload.clone();
    payload.sort_all_objects();
    let fingerprint = hex::encode(Sha256::digest(serde_json::to_vec(&payload)?));
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            if !scope.claim_replay(&id).await? {
                return Err(crate::domains::work::conflict(
                    "A request with this idempotency key is in progress.",
                ));
            }
            let now = crate::domains::tables_lists::now();
            if let Some(record) = api_replays::receipt(scope, &id, now).await? {
                return if record.payload_hash == fingerprint {
                    Ok((u16::try_from(record.status)?, approval_receipt(record.body)))
                } else {
                    Err(crate::domains::work::conflict(
                        "This idempotency key already has a different request.",
                    ))
                };
            }
            if let Some((status, body)) =
                php_approval_receipt(scope, actor, operation, key, &payload).await?
            {
                return Ok((status, approval_receipt(body)));
            }
            let (status, body) = scope.serialize(async || create().await).await?;
            api_replays::store(
                scope,
                id,
                fingerprint,
                status,
                body.clone(),
                now.checked_add(24.hours())?,
            )
            .await?;
            Ok((status, body))
        })
    })
    .await
}

/// Recover the original PHP response during cutover. The older receipt table
/// had no tenant key. Its lookup binds the authenticated actor, authorized
/// workspace, exact route and idempotency key before asking for a row.
async fn php_approval_receipt(
    scope: &WorkspaceScope,
    actor: &str,
    operation: &str,
    key: &str,
    payload: &Value,
) -> laravel::Result<Option<(u16, Value)>> {
    use serde_json::json;
    let (method, path, payload, first, second) = if operation == "POST /approvals" {
        ("POST", "/approvals", payload.clone(), 201, 201)
    } else if let Some(path) = operation.strip_prefix("DELETE ") {
        // Work's multi-status DELETE commands are the governed lifecycle routes.
        let payload = if path.ends_with("/purge") {
            json!([])
        } else {
            json!({"on_behalf_of": null})
        };
        ("DELETE", path, payload, 202, 204)
    } else {
        return Ok(None);
    };
    let path = format!("api/v1/workspaces/{}{path}", scope.id());
    let identity = php_json_hash(&json!([actor, scope.id(), method, path, key]))?;
    let Some((status, fingerprint, body)) = global_tables::legacy_work_receipt(&identity).await?
    else {
        return Ok(None);
    };
    if fingerprint != php_json_hash(&payload)? {
        return Err(crate::domains::work::conflict(
            "This idempotency key already has a different request.",
        ));
    }
    let status = u16::try_from(status)?;
    if status != first && status != second {
        return Err(laravel::Error::msg("Invalid legacy Work receipt status."));
    }
    let body = if status == 204 {
        Value::Null
    } else {
        serde_json::from_str(&body)?
    };
    Ok(Some((status, body)))
}

/// Adapt only older approval snapshots, preserving their original decision
/// state and status rather than projecting the current approval on a retry.
fn approval_receipt(mut body: Value) -> Value {
    use serde_json::json;
    let boxed = body.get("approval").is_some();
    let candidate = if boxed {
        body.get_mut("approval")
    } else {
        Some(&mut body)
    };
    if let Some(record) = candidate.and_then(Value::as_object_mut)
        && record.contains_key("can_resolve")
        && record.contains_key("purge")
    {
        let response = match (
            record.get("status").and_then(Value::as_str),
            record
                .get("responder")
                .filter(|actor| actor["id"].is_string()),
            record.get("responded_at").filter(|at| at.is_string()),
        ) {
            (Some(decision @ ("approved" | "rejected")), Some(actor), Some(at)) => json!([{
                "actor": { "id": actor["id"], "name": actor["name"], "type": actor["type"], "avatar_url": actor["avatar_url"] },
                "decision": decision,
                "decided_at": at,
            }]),
            _ => json!([]),
        };
        record.entry("required_approvals").or_insert(json!(1));
        record.entry("decisions").or_insert(response);
        record.entry("trash").or_insert(Value::Null);
    }
    body
}

/// PHP's JSON encoder escapes forward slashes and all non-ASCII characters.
/// Its defaults are part of deployed replay fingerprints and selection pins.
pub(crate) fn php_json_hash(value: &Value) -> laravel::Result<String> {
    use std::fmt::Write as _;
    let mut serialized = String::new();
    for ch in serde_json::to_string(value)?.chars() {
        match ch {
            '/' => serialized.push_str(r"\/"),
            ch if ch.is_ascii() => serialized.push(ch),
            ch => {
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    write!(&mut serialized, r"\u{unit:04x}")?;
                }
            }
        }
    }
    Ok(hex::encode(Sha256::digest(serialized)))
}
