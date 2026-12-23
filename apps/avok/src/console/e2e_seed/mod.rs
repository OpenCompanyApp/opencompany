//! Additive fixture runner for the backend-neutral browser suite.

mod account;
mod agents_people;
mod chat;
mod docs;
mod files_calendar;
mod integrations;
mod purge;
mod routines_dev;
mod tables_lists;
mod work;
mod workspace_admin;

use laravel::{
    console::{Console, command},
    str::Uuid,
};

use crate::{
    http::auth::AuthorizedWorkspace,
    models::global_tables::{self, NewWorkspace},
};

const OWNER: &str = "owner@example.test";
const SLUG: &str = "test-workspace";

/// Seed browser fixtures only against an explicitly testing installation.
#[command("e2e:seed")]
async fn seed_e2e(console: &mut Console) -> u8 {
    if laravel::config().app.env.as_str() != "testing" {
        console.error("E2E fixtures require APP_ENV=testing.");
        return 1;
    }
    if run().await.is_err() {
        console.error("The E2E fixture workspace could not be seeded.");
        return 1;
    }
    0
}

/// Resolve the existing base fixture or bootstrap it on the empty E2E database.
/// Area seeders only receive the resulting authorized fixture workspace.
async fn run() -> laravel::Result<()> {
    let (owner, workspace) = match global_tables::account_by_email(OWNER).await? {
        Some(owner) => {
            let membership = global_tables::memberships(&owner.id)
                .await?
                .into_iter()
                .find(|member| member.workspace.slug == SLUG && member.role == "owner")
                .ok_or_else(|| laravel::Error::msg("The E2E owner has no fixture workspace."))?;
            (owner, membership.workspace)
        }
        None => {
            let hash = laravel::hash::make("Fixture-password-2026").await?;
            global_tables::bootstrap(
                "Test Owner",
                OWNER,
                hash.as_str(),
                NewWorkspace {
                    name: "Test Workspace",
                    slug: SLUG,
                    icon: "ph:buildings",
                    color: "neutral",
                },
            )
            .await?
            .ok_or_else(|| {
                laravel::Error::msg(
                    "E2E bootstrap requires an empty database or the existing fixture owner.",
                )
            })?
        }
    };
    global_tables::verify_account(&owner.id, OWNER).await?;
    let authorized =
        AuthorizedWorkspace::read_for_human(&owner.id, Uuid::parse_str(&workspace.id)?).await?;
    agents_people::seed(&authorized, &owner.id).await?;
    account::seed(&authorized, &owner.id).await?;
    chat::seed(authorized.scope(), &owner.id).await?;
    docs::seed(&authorized, &owner.id).await?;
    tables_lists::seed(authorized.scope(), &owner.id).await?;
    // The folder fixtures use the same local default disk as Workspace Admin.
    workspace_admin::seed(authorized.scope()).await?;
    files_calendar::seed(&authorized, &owner.id).await?;
    work::seed(&authorized, &owner.id).await?;
    integrations::seed(&authorized).await?;
    routines_dev::seed(authorized.scope(), &owner.id).await?;
    purge::seed().await
}
