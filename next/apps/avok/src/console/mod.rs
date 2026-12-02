//! Application console entry points and future scheduled tasks.

use laravel::console::{Console, command};

mod e2e_seed;

/// Seed browser fixtures only against an explicitly testing installation.
#[command("e2e:seed")]
async fn seed_e2e(console: &mut Console) -> u8 {
    if laravel::config().app.env.as_str() != "testing" {
        console.error("E2E fixtures require APP_ENV=testing.");
        return 1;
    }
    if e2e_seed::run().await.is_err() {
        console.error("The E2E fixture workspace could not be seeded.");
        return 1;
    }
    0
}

/// Reconcile abandoned agent workers on the framework's scheduler.
#[command("agent-runs:reconcile")]
async fn reconcile_runs(console: &mut Console) -> u8 {
    if crate::domains::runtime::reconcile_runs().await.is_err() {
        console.error("One or more agent-run leases could not be reconciled.");
        return 1;
    }
    0
}
/// Perform the table area's 30-day trash retention.
#[command("tables:purge-expired")]
async fn purge_expired_tables(console: &mut Console) -> u8 {
    if crate::domains::tables_lists::schema::purge_expired()
        .await
        .is_err()
    {
        console.error("One or more expired table definitions could not be purged.");
        return 1;
    }
    0
}
