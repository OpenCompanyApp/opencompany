//! Repair interrupted Telegram delivery.

use laravel::console::{Console, command};

/// Republish committed Telegram inbox and outbox work after interruptions.
#[command("telegram:reconcile")]
async fn reconcile_telegram(console: &mut Console) -> u8 {
    if crate::domains::telegram::reconcile().await.is_err() {
        console.error("One or more Telegram queue entries could not be reconciled.");
        return 1;
    }
    0
}
