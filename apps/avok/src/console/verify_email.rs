//! Finish an account's setup on a server that does not send mail.

use laravel::console::{Console, command};

use crate::domains::account::verification::{Outcome, verify_as_operator};

/// Verify an account's email address without sending a link.
#[command("accounts:verify-email")]
async fn verify_email(
    /// The address the account was registered with.
    email: String,
    console: &mut Console,
) -> laravel::Result<u8> {
    Ok(match verify_as_operator(email.trim()).await? {
        Outcome::Verified => {
            console.info("The account is verified.");
            0
        }
        Outcome::AlreadyVerified => {
            console.info("The account was already verified.");
            0
        }
        Outcome::UnknownAccount => {
            console.error("No account uses this address.");
            1
        }
    })
}
