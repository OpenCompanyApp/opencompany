//! Identity fixtures for the authorization and area HTTP tests.

/// Create a fixture human of this ID and bind a real membership to it. The
/// test owns the transaction; production paths use the identity repositories.
pub async fn actor_in_workspace(
    user_id: &str,
    workspace_id: laravel::str::Uuid,
    role: &str,
) -> laravel::Result<()> {
    laravel::db::query!(
        "INSERT INTO users (id, name, type) VALUES ({user_id}, {user_id}, 'human') ON CONFLICT (id) DO NOTHING"
    )
    .execute()
    .await?;
    let slug = workspace_id.to_string();
    laravel::db::query!(
        "INSERT INTO workspaces (id, name, slug) VALUES ({workspace_id}, 'Test workspace', {slug}) ON CONFLICT (id) DO NOTHING"
    ).execute().await?;
    let membership_id = laravel::str::uuid();
    laravel::db::query!(
        "INSERT INTO workspace_members (id, workspace_id, user_id, role) VALUES ({membership_id}, {workspace_id}, {user_id}, {role})"
    )
    .execute()
    .await?;
    Ok(())
}
