//! Routine mutations use the shared v1 receipt and publish after it commits.

use laravel::{
    http::{Json, Request, StatusCode},
    str::Uuid,
};
use serde_json::Value;

use crate::{
    domains::runtime::worker::ProcessAgentRun, http::handlers::api_v1::replay,
    models::workspace_scope::WorkspaceScope,
};

/// Hold the routine workspace fence inside the shared receipt transaction.
/// A replay returns the persisted response and has no new runs to publish.
pub(super) async fn execute(
    scope: &WorkspaceScope,
    actor: &str,
    request: &Request,
    payload: &Value,
    status: StatusCode,
    action: impl std::future::Future<Output = laravel::Result<(Value, Vec<Uuid>)>> + Send,
) -> laravel::Result<Value> {
    let mut runs = Vec::new();
    let (_, Json(body)) = replay::command(scope, actor, request, payload, || {
        Box::pin(async {
            let (body, staged) = scope.serialize(async || action.await).await?;
            runs = staged;
            Ok((status, Json(body)))
        })
    })
    .await?;
    for run in runs {
        if ProcessAgentRun::publish(scope, run).await.is_err() {
            // The committed runtime row remains eligible for reconciliation.
            eprintln!("Routine run publication deferred to reconciliation.");
        }
    }
    Ok(body)
}
