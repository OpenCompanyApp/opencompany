//! Browser fixture parity with the PHP Base and AgentsPeople seeders.

use crate::{
    domains::agents::{CreateAgent, provision_profile},
    http::auth::AuthorizedWorkspace,
    models::{agents, global_tables},
};

/// Provision the owner, a teammate and a managed agent with editable prompt
/// files. The configured local provider fixture makes no inference requests.
pub(super) async fn seed(workspace: &AuthorizedWorkspace, owner: &str) -> laravel::Result<()> {
    const MODEL: &str = "test-agent-model";
    let scope = workspace.scope();
    global_tables::seed_directory_member(scope).await?;
    scope
        .serialize(async || {
            let catalog = opencompany_ai::Catalog::bundled()?;
            let provider = catalog
                .providers()
                .find(|provider| provider.auth == opencompany_ai::AuthMode::None)
                .ok_or_else(|| laravel::Error::msg("No local provider for the browser fixture."))?;
            let config = serde_json::json!({
                "url": provider.default_url,
                "models": {MODEL: "Test Agent Model"},
            });
            let config = laravel::crypt::encrypt_string(&serde_json::to_string(&config)?)?;
            agents::seed_model_settings(scope, &provider.id, &config).await?;

            let identity_text = "# Identity\n\n- **Name**: Test Agent";
            if let Some(agent) = agents::fixture_agent(scope, "Test Agent").await? {
                let agent = agents::write_profile(
                    scope,
                    &agent,
                    agents::ProfileChanges {
                        manager_id: Some(Some(owner.to_owned())),
                        ..Default::default()
                    },
                )
                .await?;
                if agent.docs_folder_id.is_none() {
                    let folder = agents::identity::provision(
                        scope,
                        &agent,
                        owner,
                        [identity_text, "# Operating Instructions", "# Memory"],
                    )
                    .await?;
                    agents::attach_identity(scope, &agent, &folder).await?;
                }
            } else {
                provision_profile(
                    scope,
                    owner,
                    &CreateAgent {
                        name: "Test Agent".to_owned(),
                        agent_type: "writer".to_owned(),
                        brain: format!("{}:{MODEL}", provider.id),
                        current_task: None,
                        manager_id: Some(owner.to_owned()),
                        is_ephemeral: false,
                        identity: [Some(identity_text.to_owned()), None, None],
                    },
                )
                .await?;
            }
            Ok(())
        })
        .await
}
