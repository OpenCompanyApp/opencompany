//! Dedicated Team fixture for the two-person browser purge flow.

use laravel::str::Uuid;

use crate::{
    domains::tables_lists::now,
    http::auth::AuthorizedWorkspace,
    models::{global_tables, tables::repository},
};

/// Provision the fixture's distinct owner and approver, then seed one
/// expired trash item for each Playwright color scheme.
pub(super) async fn seed() -> laravel::Result<()> {
    let (owner, workspace) = global_tables::seed_purge_workspace().await?;
    let authorized =
        AuthorizedWorkspace::read_for_human(&owner, Uuid::parse_str(&workspace)?).await?;
    let scope = authorized.scope();
    scope
        .serialize(async || repository::seed_retired_inventory(scope, &owner, now()).await)
        .await
}
