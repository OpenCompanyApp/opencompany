//! Application console entry points and future scheduled tasks.

use laravel::console::{Console, command};

mod e2e_seed;
mod verify_email;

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

/// Purge expired Files trash under the workspace's preset and retire replay receipts.
#[command("files:purge-expired")]
async fn purge_expired_files(console: &mut Console) -> u8 {
    async fn sweep() -> laravel::Result<()> {
        let log = laravel::resolve::<crate::domains::events::EventLog>().await?;
        let settings = laravel::resolve::<crate::config::files::FileSettings>().await?;
        crate::domains::files::trash::sweep(&log, &settings).await
    }

    if sweep().await.is_err() {
        console.error("One or more expired Files entries could not be purged.");
        return 1;
    }
    0
}

/// Claim due slots through the workspace event log before queue publication.
#[command("routines:tick")]
async fn tick_routines(console: &mut Console) -> u8 {
    match crate::domains::routines::tick(laravel::time::Timestamp::now()).await {
        Ok(count) => {
            if count > 0 {
                console.info(format!("Dispatched {count} routine(s)."));
            }
            0
        }
        Err(_) => {
            console.error("One or more routine slots could not be dispatched.");
            1
        }
    }
}

/// Purge expired definitions only when the current preset permits it.
#[command("routines:purge-expired")]
async fn purge_expired_routines(console: &mut Console) -> u8 {
    if crate::domains::routines::purge_expired().await.is_err() {
        console.error("One or more expired routines could not be purged.");
        return 1;
    }
    0
}

/// Republish committed Telegram inbox and outbox work after interruptions.
#[command("telegram:reconcile")]
async fn telegram_reconcile(console: &mut Console) -> u8 {
    if crate::domains::telegram::reconcile().await.is_err() {
        console.error("One or more Telegram queue entries could not be reconciled.");
        return 1;
    }
    0
}

/// Dispatch stale MCP discoveries and purge expired OAuth grants each hour.
#[command("mcp:refresh-tools")]
async fn refresh_mcp_tools(console: &mut Console) -> u8 {
    if crate::domains::integrations::mcp::runtime::queue_refresh()
        .await
        .is_err()
    {
        console.error("MCP tool refresh jobs could not be dispatched.");
        return 1;
    }
    0
}
