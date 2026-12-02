//! Routine fixtures shared with the PHP browser suite.

use laravel::time::Timestamp;

use crate::{
    domains::routines::schedule::occurrences,
    models::{
        agents,
        routines::{self, RoutineWrite},
        workspace_scope::WorkspaceScope,
    },
};

/// Store inactive agent and archived script fixtures without provider or
/// engine calls. The archived bytes remain inspectable on any installation.
pub(super) async fn seed(scope: &WorkspaceScope, owner: &str) -> laravel::Result<()> {
    scope
        .serialize(async || {
            let agent = agents::fixture_agent(scope, "Test Agent")
                .await?
                .ok_or_else(|| laravel::Error::msg("Missing the E2E routine agent."))?
                .id;
            fixture(
                scope,
                owner,
                &agent,
                "60b7444a-c6e9-4ebe-9db5-53b979f7ade2",
                true,
            )
            .await?;
            fixture(
                scope,
                owner,
                &agent,
                "689feb58-58d6-4f3d-b8bd-9dda1dd80e71",
                false,
            )
            .await
        })
        .await
}

async fn fixture(
    scope: &WorkspaceScope,
    owner: &str,
    agent: &str,
    id: &str,
    script: bool,
) -> laravel::Result<()> {
    if routines::definition(scope, id, false).await?.is_some() {
        return Ok(());
    }
    let cron = "0 9 * * *";
    let [next] = occurrences(cron, "UTC", Timestamp::now())?;
    let mut changes = RoutineWrite {
        created_by_id: Some(owner.into()),
        agent_id: Some(agent.into()),
        is_active: Some(false),
        cron_expression: Some(cron.into()),
        next_run_at: Some(Some(next)),
        ..Default::default()
    };
    if script {
        changes.name = Some("Archived script fixture".into());
        changes.kind = Some("script".into());
        changes.script = Some("  legacy_fixture = true\n".into());
    } else {
        changes.name = Some("Daily summary fixture".into());
        changes.instructions = Some("Summarize yesterday.".into());
    }
    let row = routines::save(scope, id, changes, true).await?;
    if script {
        routines::archive_source(scope, &row).await?;
    }
    Ok(())
}
