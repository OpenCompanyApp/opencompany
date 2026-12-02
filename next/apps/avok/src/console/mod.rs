//! Application console entry points and future scheduled tasks.

use laravel::console::{Console, command};

/// Reserve the Playwright seed command. Fail explicitly until the E2E dataset
/// and its test-environment guards are implemented.
#[command("e2e:seed")]
async fn seed_e2e(console: &mut Console) -> u8 {
    console.error("OpenCompany E2E fixtures are not available in the Rust application yet.");
    1
}
