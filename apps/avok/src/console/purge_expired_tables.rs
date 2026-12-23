//! Table trash retention.

use laravel::console::{Console, command};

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
