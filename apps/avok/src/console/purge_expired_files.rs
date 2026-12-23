//! Files trash retention.

use laravel::console::{Console, command};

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
