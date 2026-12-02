//! Browser fixtures for the account profile and workspace palette.

use crate::{
    domains::chat::{ChatAccess, create_channel},
    http::auth::AuthorizedWorkspace,
    models::{chat::ChannelKind, global_tables},
};

/// Install the profile fixtures for both themes. The Telegram integration,
/// linked identity and approval fixtures belong to the app-side adapter.
pub(super) async fn seed(workspace: &AuthorizedWorkspace, owner: &str) -> laravel::Result<()> {
    let scope = workspace.scope();
    scope
        .serialize(async || {
            for mode in ["light", "dark"] {
                let name = format!("Account Fixture {mode}");
                let email = format!("account-{mode}@example.test");
                global_tables::seed_account_member(scope, &name, &email, "Fixture-password-2026")
                    .await?;
            }
            let access = ChatAccess::human(workspace, owner);
            if !access
                .readable_channels(Some(ChannelKind::Public), None)
                .await?
                .iter()
                .any(|channel| channel.name == "Account Fixtures")
            {
                create_channel(&access, "Account Fixtures", ChannelKind::Public, None, &[]).await?;
            }
            Ok(())
        })
        .await
}
