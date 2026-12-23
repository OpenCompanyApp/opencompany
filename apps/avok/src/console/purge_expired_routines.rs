//! Routine trash retention.

use laravel::console::{Console, command};

/// Purge expired definitions only when the current preset permits it.
#[command("routines:purge-expired")]
async fn purge_expired_routines(console: &mut Console) -> u8 {
    if crate::domains::routines::purge_expired().await.is_err() {
        console.error("One or more expired routines could not be purged.");
        return 1;
    }
    0
}
