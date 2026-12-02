//! Work fixtures mirrored from the PHP browser suite seeder.

use crate::{
    http::auth::AuthorizedWorkspace,
    models::{
        runtime::{RunTask, ToolStep, seed_fixture_agent},
        work::tasks::{self, TaskDraft},
        workspace_scope::WorkspaceScope,
    },
};

/// Create separate fixtures for the Light and Dark browser test projects.
pub(super) async fn seed(workspace: &AuthorizedWorkspace, owner: &str) -> laravel::Result<()> {
    let scope = workspace.scope();
    scope
        .serialize(async || {
            let agent = seed_fixture_agent(scope).await?;
            for mode in ["Light", "Dark"] {
                let root = task_fixture(
                    scope,
                    owner,
                    TaskDraft {
                        title: Some(format!("Review onboarding checklist ({mode})")),
                        description: Some(Some("Check the migration notes.".into())),
                        ..Default::default()
                    },
                )
                .await?;
                let description = "Read the migration notes";
                if !tasks::steps(scope, root.id)
                    .filter(ToolStep::description.eq(description))
                    .exists()
                    .await?
                {
                    tasks::add_step(scope, root.id, description, "action").await?;
                }
                task_fixture(
                    scope,
                    owner,
                    TaskDraft {
                        title: Some(format!("Check permissions ({mode})")),
                        parent: Some(root.id),
                        ..Default::default()
                    },
                )
                .await?;
                let title = format!("Review access request ({mode})");
                crate::models::work::approvals::seed_preview(scope, &agent, &title).await?;
            }
            Ok(())
        })
        .await
}

/// Reuse the named fixture, keeping its ID stable between browser launches.
async fn task_fixture(
    scope: &WorkspaceScope,
    owner: &str,
    draft: TaskDraft,
) -> laravel::Result<RunTask> {
    if let Some(title) = draft.title.as_deref()
        && let Some(row) = tasks::find_title(scope, title).await?
    {
        return Ok(row);
    }
    tasks::create_task(scope, owner, &draft).await
}
