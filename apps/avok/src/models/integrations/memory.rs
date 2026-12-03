//! Own the workspace settings projection and invalidate legacy vector caches.

use serde_json::{Map, Value};

use crate::models::workspace_scope::WorkspaceScope;

/// Read current memory overrides from the selected workspace.
pub(crate) async fn values(scope: &WorkspaceScope) -> laravel::Result<Map<String, Value>> {
    Ok(
        crate::models::workspace_admin::settings::category(scope, "memory")
            .await?
            .into_iter()
            .map(|row| (row.key, row.value))
            .collect(),
    )
}

/// Serialize the model swap and vector invalidation with other workspace writes.
pub(crate) async fn mutate<T: Send>(
    scope: &WorkspaceScope,
    operation: impl AsyncFnOnce() -> laravel::Result<T> + Send,
) -> laravel::Result<T> {
    scope.serialize(operation).await
}

/// Save only validated memory overrides on the current workspace transaction.
pub(crate) async fn put(scope: &WorkspaceScope, fields: Map<String, Value>) -> laravel::Result<()> {
    let patch = Map::from_iter([("memory".into(), Value::Object(fields))]);
    crate::models::workspace_admin::settings::patch(scope, patch).await
}
