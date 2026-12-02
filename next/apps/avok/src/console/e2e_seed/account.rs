//! Browser fixtures for the account profile, palette and Telegram Mini App.

use crate::{
    domains::chat::{ChatAccess, create_channel},
    http::auth::AuthorizedWorkspace,
    models::{account::fixtures, agents, chat::ChannelKind, global_tables},
};

/// Install the PHP AccountSeeder fixtures for both themes. Reuse the owner
/// and Test Agent created by the base fixture runner.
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
            let channel = match access
                .readable_channels(Some(ChannelKind::Public), None)
                .await?
                .into_iter()
                .find(|channel| channel.name == "Account Fixtures")
            {
                Some(channel) => channel,
                None => {
                    create_channel(&access, "Account Fixtures", ChannelKind::Public, None, &[])
                        .await?
                }
            };
            let agent = agents::fixture_agent(scope, "Test Agent")
                .await?
                .ok_or_else(|| {
                    laravel::Error::msg("Account fixtures require the base fixture agent.")
                })?;
            fixtures::seed_telegram(scope, owner, &agent.id, &channel.id).await
        })
        .await
}
