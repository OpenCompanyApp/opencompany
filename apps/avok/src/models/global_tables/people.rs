//! Human and agent facts inside an authorized workspace.

use laravel::{db, str::Uuid};

use crate::models::workspace_scope::WorkspaceScope;

/// Projection for listing or attaching a participant. The query requires a
/// previously authorized scope for both humans and agents.
pub(in crate::models) async fn scoped_participants(
    scope: &WorkspaceScope,
    ids: Option<&[String]>,
) -> laravel::Result<Vec<crate::models::workspaces::Participant>> {
    let workspace = scope.id();
    let ids = ids.map(serde_json::to_string).transpose()?;
    db::query!(
        "SELECT u.id, u.name, u.type AS kind, u.avatar, u.agent_type, u.status, u.presence
              FROM public.users u WHERE
              ((u.type = 'agent' AND u.workspace_id = {workspace})
                OR (u.type = 'human' AND EXISTS (SELECT 1 FROM public.workspace_members m
                         WHERE m.workspace_id = {workspace} AND m.user_id = u.id)))
              AND ({ids}::jsonb IS NULL OR jsonb_exists({ids}::jsonb, u.id))
              ORDER BY u.name, u.id"
    )
    .select_as()
    .await
}

/// Return only the agent facts and configured grants in an authorized workspace.
pub(crate) async fn agent_facts(
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<opencompany_authz::facts::Agent>> {
    use opencompany_authz::facts::{Agent, Permission, PermissionRule};

    let workspace = scope.id();
    let row = db::query!(
        "SELECT u.name, u.manager_id FROM public.users u
                        WHERE u.id = {id} AND u.workspace_id = {workspace} AND u.type = 'agent'"
    )
    .select_one()
    .await?;
    let Some(row) = row else { return Ok(None) };
    let grants = db::query!(
        "SELECT p.scope_type, p.scope_key, p.permission, p.requires_approval
        FROM public.agent_permissions p JOIN public.users u ON u.id = p.agent_id
        WHERE u.id = {id} AND u.workspace_id = {workspace} AND u.type = 'agent'
          AND p.scope_type IN ('channel', 'agent')"
    )
    .select()
    .await?;
    let mut facts = Agent {
        name: Some(row.try_get("name")?),
        workspace_id: Some(workspace.to_string()),
        manager_id: row.try_get("manager_id")?,
        channel_grants: None,
        contact_rules: Default::default(),
    };
    for row in grants {
        let kind: String = row.try_get("scope_type")?;
        let key: String = row.try_get("scope_key")?;
        let permission = match row.try_get::<String>("permission")?.as_str() {
            "allow" => Permission::Allow,
            _ => Permission::Deny,
        };
        if kind == "channel" && permission == Permission::Allow {
            facts.channel_grants.get_or_insert_with(Vec::new).push(key);
        } else if kind == "agent" {
            facts.contact_rules.insert(
                key,
                PermissionRule {
                    permission,
                    requires_approval: row.try_get("requires_approval")?,
                },
            );
        }
    }
    Ok(Some(facts))
}

/// Resolve global human profiles through a fixed workspace membership join.
/// The directional keyset keeps both forward and reverse reads indexable and bounded.
pub(in crate::models) async fn directory_people(
    scope: &WorkspaceScope,
    person: Option<&str>,
    cursor: Option<&crate::models::directory_page::DirectoryCursor>,
    limit: u32,
) -> laravel::Result<Vec<crate::models::people::Person>> {
    let workspace = scope.id();
    let edge_name = cursor.map(|edge| edge.name.as_str());
    let edge_id = cursor.map(|edge| edge.id.as_str());
    let forward = cursor.is_none_or(|edge| edge.next);
    let limit = i64::from(limit);
    db::query!(
        "SELECT u.id, u.name, u.email, u.avatar AS avatar_url, u.presence,
                to_char(u.last_seen_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS last_seen_at,
                to_char(COALESCE(u.created_at, TIMESTAMP '1970-01-01'), 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created_at
         FROM public.workspace_members m JOIN public.users u ON u.id = m.user_id
         WHERE m.workspace_id = {workspace} AND u.type = 'human'
           AND ({person}::text IS NULL OR u.id = {person})
           AND ({edge_id}::text IS NULL
                OR ({forward} AND (u.name, u.id) > ({edge_name}, {edge_id}))
                OR (NOT {forward} AND (u.name, u.id) < ({edge_name}, {edge_id})))
         ORDER BY CASE WHEN {forward} THEN u.name END, CASE WHEN {forward} THEN u.id END,
                  CASE WHEN NOT {forward} THEN u.name END DESC, CASE WHEN NOT {forward} THEN u.id END DESC
         LIMIT {limit}"
    )
    .select_as()
    .await
}

/// Mutate only the caller's human account while their path membership exists.
/// Row locking ensures parallel tabs compare against the latest status.
pub(in crate::models) async fn record_heartbeat(
    scope: &WorkspaceScope,
    actor: &str,
    presence: &str,
) -> laravel::Result<Option<bool>> {
    let workspace = scope.id();
    db::query!(
        "WITH prior AS (
            SELECT u.id, u.presence FROM public.users u
            WHERE u.id = {actor} AND u.type = 'human' AND EXISTS (
                SELECT 1 FROM public.workspace_members m WHERE m.user_id = u.id AND m.workspace_id = {workspace}
            ) FOR UPDATE OF u
         )
         UPDATE public.users u SET presence = {presence}, last_seen_at = timezone('UTC', now()),
                                   updated_at = timezone('UTC', now())
         FROM prior WHERE u.id = prior.id RETURNING u.presence IS DISTINCT FROM prior.presence AS changed"
    )
    .select_one()
    .await?
    .map(|row| row.try_get("changed"))
    .transpose()
}

/// Other workspaces in which the already-authenticated human has a membership.
/// The publisher refreshes read authority independently for each workspace.
pub(in crate::models) async fn presence_workspaces(scope: &WorkspaceScope, actor: &str) -> laravel::Result<Vec<Uuid>> {
    let workspace = scope.id();
    db::query!(
        "SELECT workspace_id FROM public.workspace_members WHERE user_id = {actor} AND workspace_id <> {workspace}"
    )
    .select()
    .await?
    .into_iter()
    .map(|row| row.try_get("workspace_id"))
    .collect()
}

/// Convert retained history's foreign-key violation to the v1 conflict status.
pub(in crate::models) fn agent_removal_error(error: laravel::Error) -> laravel::Error {
    if db::is_foreign_key_violation(&error) {
        return laravel::abort(409);
    }
    error
}

/// Find named workspace members and resident agents. Match human email only
/// after restricting the candidate to a member of this authorized workspace.
pub(crate) async fn search_workspace_people(
    scope: &WorkspaceScope,
    term: &str,
    kind: Option<&str>,
) -> laravel::Result<Vec<crate::models::workspaces::Participant>> {
    let workspace = scope.id();
    db::query!(
        "SELECT u.id, u.name, u.type AS kind, u.avatar, u.agent_type, u.status, u.presence
         FROM public.users u
         WHERE ((u.type = 'agent' AND u.workspace_id = {workspace})
              OR (u.type = 'human' AND EXISTS (
                  SELECT 1 FROM public.workspace_members m
                  WHERE m.workspace_id = {workspace} AND m.user_id = u.id)))
           AND ({kind}::varchar IS NULL OR u.type = {kind})
           AND (strpos(lower(u.name), lower({term})) > 0
                OR strpos(lower(u.email), lower({term})) > 0)"
    )
    .select_as()
    .await
}

/// Read only participant data needed by the ICS writer after scoped event resolution.
pub(in crate::models) async fn calendar_participant_email(
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<String>> {
    let workspace = scope.id();
    let Some(row) = db::query!(
        "SELECT u.email FROM public.users u WHERE u.id = {id} AND (
            (u.type = 'agent' AND u.workspace_id = {workspace}) OR
            (u.type = 'human' AND EXISTS (SELECT 1 FROM public.workspace_members m
                WHERE m.workspace_id = {workspace} AND m.user_id = u.id)))"
    )
    .select_one()
    .await?
    else {
        return Ok(None);
    };
    row.try_get("email")
}
