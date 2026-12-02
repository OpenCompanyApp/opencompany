//! Workspace overrides in the existing settings table. Null clears an override.

use laravel::{
    Result,
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use serde_json::{Map, Value};

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

/// Legacy JSON settings owned by one workspace, independent of global config.
#[model(table = "app_settings")]
pub struct Setting {
    pub id: String,
    pub workspace_id: Uuid,
    pub category: String,
    pub key: String,
    pub value: Value,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for Setting {
    type Owner = Direct;
}
impl WorkspaceOwned for Setting {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Fetch the admin categories only. Integration and memory settings have their own API.
pub(crate) async fn list(scope: &WorkspaceScope) -> Result<Vec<Setting>> {
    scope
        .query::<Setting>()
        .filter(Setting::category.is_in([
            "organization",
            "agents",
            "notifications",
            "policies",
            "web",
        ]))
        .get()
        .await
}

/// Read one scoped settings category for an area that owns its schema.
pub(crate) async fn category(scope: &WorkspaceScope, category: &str) -> Result<Vec<Setting>> {
    scope
        .query::<Setting>()
        .filter(Setting::category.eq(category))
        .get()
        .await
}

/// Apply the validated overrides on the current workspace transaction. The
/// workspace root lock serializes inserts against the workspace/key constraint.
pub(crate) async fn patch(scope: &WorkspaceScope, categories: Map<String, Value>) -> Result<()> {
    for (category, fields) in categories {
        let Value::Object(fields) = fields else {
            continue;
        };
        for (key, mut value) in fields {
            let previous = scope
                .query::<Setting>()
                .filter(Setting::key.eq(key.as_str()))
                .first()
                .await?;
            if value.is_null() {
                if let Some(previous) = previous {
                    WorkspaceScope::delete::<Setting>(scope, previous.id).await?;
                }
                continue;
            }
            if key == "action_policies"
                && let Some(policies) = value.as_array_mut()
            {
                for policy in policies.iter_mut().filter_map(Value::as_object_mut) {
                    let threshold = policy.remove("cost_threshold").unwrap_or(Value::Null);
                    policy.insert("costThreshold".into(), threshold);
                }
            }
            let now = laravel::now().timestamp();
            let changes = ScopedChanges::default()
                .set(Setting::value, value)?
                .set(Setting::category, category.as_str())?
                .set(Setting::updated_at, Some(now))?;
            if let Some(previous) = previous {
                WorkspaceScope::update(scope, previous.id, changes).await?;
            } else {
                let changes = changes
                    .set(Setting::key, key)?
                    .set(Setting::created_at, Some(now))?;
                WorkspaceScope::create(scope, Uuid::new_v4().to_string(), (), changes).await?;
            }
        }
    }
    Ok(())
}

/// Find or create the stable local disk used by the standalone SPA suite.
pub(crate) async fn seed_disk(scope: &WorkspaceScope) -> Result<()> {
    use crate::models::workspaces::WorkspaceDisk;

    let name = "Fixture local disk";
    scope
        .serialize(async || {
            if !scope
                .query::<WorkspaceDisk>()
                .filter(WorkspaceDisk::name.eq(name))
                .exists()
                .await?
            {
                WorkspaceScope::create(
                    scope,
                    Uuid::new_v4().to_string(),
                    (),
                    ScopedChanges::default()
                        .set(WorkspaceDisk::name, name)?
                        .set(WorkspaceDisk::driver, "local")?
                        .set(WorkspaceDisk::enabled, true)?
                        .set(WorkspaceDisk::is_default, true)?,
                )
                .await?;
            }
            Ok(())
        })
        .await
}

/// Resolve configuration only in the currently authorized workspace.
pub(crate) async fn disk(
    scope: &WorkspaceScope,
    id: String,
) -> Result<crate::models::workspaces::WorkspaceDisk> {
    scope.find(id).await?.ok_or_else(|| laravel::abort(404))
}
