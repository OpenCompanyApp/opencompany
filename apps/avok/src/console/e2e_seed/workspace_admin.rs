//! Workspace admin fixtures for the browser suite.

use crate::models::{workspace_admin::settings, workspace_scope::WorkspaceScope};

/// Add the local fixture disk to the workspace selected by the base seeder.
pub(super) async fn seed(scope: &WorkspaceScope) -> laravel::Result<()> {
    settings::seed_disk(scope).await
}
