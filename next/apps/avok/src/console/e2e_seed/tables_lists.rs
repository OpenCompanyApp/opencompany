//! Reference inventory and list fixtures for the browser suite.

use crate::{
    domains::tables_lists::now,
    models::{
        lists::repository as lists, tables::repository as tables, workspace_scope::WorkspaceScope,
    },
};

/// Install fixture definitions once, without generating work or agent runs.
pub(super) async fn seed(scope: &WorkspaceScope, owner: &str) -> laravel::Result<()> {
    scope
        .serialize(async || {
            let at = now();
            tables::seed_inventory(scope, owner, at).await?;
            lists::seed_list(scope, owner, at).await
        })
        .await
}
