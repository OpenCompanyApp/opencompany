//! Workspace isolation for VFS persistence.

use super::*;

#[laravel::test(app = crate::testing::create)]
async fn vfs_receipts_stay_in_the_agent_workspace() -> laravel::Result<()> {
    let local = Uuid::new_v4();
    let other = Uuid::new_v4();
    let agent = "vfs-scope-agent";
    laravel::db::query!(
        "INSERT INTO public.workspaces (id, name, slug)
         VALUES ({local}, 'Local', 'vfs-local'), ({other}, 'Other', 'vfs-other')"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO public.users (id, name, type, workspace_id)
         VALUES ({agent}, 'VFS scope agent', 'agent', {local})"
    )
    .statement()
    .await?;
    let local = WorkspaceScope::new(local);
    let other = WorkspaceScope::new(other);
    let result = serde_json::json!({"status": "created"});
    remember(
        &local,
        agent,
        "test-replay",
        "write",
        "/docs/item",
        result.clone(),
    )
    .await?;
    assert_eq!(
        replay(&local, agent, "test-replay").await?,
        Some(result.clone())
    );
    assert!(replay(&other, agent, "test-replay").await?.is_none());
    assert!(
        remember(
            &other,
            agent,
            "foreign-replay",
            "write",
            "/docs/item",
            result
        )
        .await
        .is_err()
    );
    let task = Uuid::new_v4();
    let run = Uuid::new_v4();
    let workspace = local.id();
    laravel::db::query!(
        "INSERT INTO public.tasks (id, workspace_id, title, priority, agent_id, requester_id)
         VALUES ({task}, {workspace}, 'Session owner', 'medium', {agent}, {agent})"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO public.agent_runs (id, workspace_id, task_id, agent_id, kind)
         VALUES ({run}, {workspace}, {task}, {agent}, 'assigned_task')"
    )
    .statement()
    .await?;
    save(&local, run, agent, "session ciphertext".into()).await?;
    assert_eq!(
        session(&local, run, agent).await?.as_deref(),
        Some("session ciphertext")
    );
    assert!(session(&other, run, agent).await?.is_none());
    assert!(session(&local, run, "unrelated-agent").await?.is_none());
    assert!(
        save(&other, run, agent, "foreign update".into())
            .await
            .is_err()
    );
    Ok(())
}
