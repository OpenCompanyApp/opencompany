//! Persistence for the account area browser fixtures.

use laravel::{str::Uuid, time::Timestamp};

use crate::models::{
    global_tables,
    runtime::{self, RuntimeApproval},
    workspace_scope::{ScopedChanges, WorkspaceScope},
};

/// Seed the Telegram identity, bot configuration and pending approval cards
/// shared with PHP's AccountSeeder. The bot key is a local signing fixture
/// and the command makes no Telegram requests.
pub(crate) async fn seed_telegram(
    scope: &WorkspaceScope,
    owner: &str,
    agent: &str,
    channel: &str,
) -> laravel::Result<()> {
    let config = serde_json::json!({
        "api_key": "e2e-telegram-fixture",
        // Avok loads the same connection shape for webhooks and signed launches.
        "webhook_secret": "e2e-telegram-webhook-fixture",
        "bot_username": "e2e_fixture_bot",
    });
    let config = laravel::crypt::encrypt_string(&serde_json::to_string(&config)?)?;
    runtime::seed_model_settings(scope, "telegram", &config).await?;
    global_tables::seed_telegram_identity(owner).await?;
    for mode in ["light", "dark"] {
        let title = format!("Telegram rollout approval {mode}");
        let exists = scope
            .query::<RuntimeApproval>()
            .filter(RuntimeApproval::channel_id.eq(channel) & RuntimeApproval::title.eq(&title))
            .exists()
            .await?;
        if !exists {
            let now = Timestamp::now();
            WorkspaceScope::create(
                scope,
                Uuid::new_v4().to_string(),
                (),
                ScopedChanges::default()
                    .set(RuntimeApproval::kind, "action")?
                    .set(RuntimeApproval::title, title)?
                    .set(
                        RuntimeApproval::description,
                        "Exercise a signed Telegram approval.",
                    )?
                    .set(RuntimeApproval::requester_id, agent)?
                    .set(RuntimeApproval::channel_id, channel)?
                    .set(RuntimeApproval::created_at, now)?
                    .set(RuntimeApproval::updated_at, now)?,
            )
            .await?;
        }
    }
    Ok(())
}
