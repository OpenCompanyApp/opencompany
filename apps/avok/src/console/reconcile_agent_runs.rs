//! Repair agent runs whose worker died.

use laravel::console::{Console, command};

/// Reconcile abandoned agent workers on the framework's scheduler.
#[command("agent-runs:reconcile")]
async fn reconcile_agent_runs(console: &mut Console) -> u8 {
    if crate::domains::runtime::reconcile_runs().await.is_err() {
        console.error("One or more agent-run leases could not be reconciled.");
        return 1;
    }
    0
}
