//! Start routines that are due.

use laravel::console::{Console, command};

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
