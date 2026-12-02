//! Application console entry points and future scheduled tasks.

use laravel::console::{Console, command};

/// Reserve the Playwright seed command. Fail explicitly until the E2E dataset
/// and its test-environment guards are implemented.
#[command("e2e:seed")]
async fn seed_e2e(console: &mut Console) -> u8 {
    console.error("OpenCompany E2E fixtures are not available in the Rust application yet.");
    1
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
