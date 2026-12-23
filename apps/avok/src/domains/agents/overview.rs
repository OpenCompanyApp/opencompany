//! Compose agent settings from scoped repositories. A private conversation
//! cannot affect another member's task previews or option lists.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::{
    domains::{chat::ChatAccess, docs::Documents, runtime::chat_tools::chat_tool_specs},
    models::{
        agents::{
            Agent,
            grants::{self, AgentGrant},
            identity,
        },
        chat::membership,
        files::{self, WorkspaceFile},
        runtime::{overview_tasks, response_steps},
        workspaces::{Participant, participant},
    },
};

use super::{AgentAccess, read, resources::created_at};

/// Collect the identity summary, reporting hierarchy and visible runtime state.
pub(crate) async fn overview(access: &AgentAccess<'_>, id: &str) -> laravel::Result<Value> {
    let agent = read(access, id).await?;
    let scope = access.workspace.scope();
    // The summary quotes IDENTITY.md. Everyone else gets the profile fields.
    let identity_files = if access.allows("agent.read_identity", &agent) {
        identity::files(scope, &agent).await?
    } else {
        Vec::new()
    };
    let identity = identity_summary(
        &agent,
        identity_files
            .iter()
            .find(|doc| doc.title == "IDENTITY.md")
            .map_or("", |doc| doc.content.as_str()),
    );
    let manager = match &agent.manager_id {
        Some(id) => participant(scope, id).await?.map(participant_resource),
        None => None,
    };
    let direct_reports = crate::models::agents::reports(scope, id)
        .await?
        .into_iter()
        .map(|report| {
            json!({
                "id": report.id, "name": report.name, "type": "agent",
                "agent_type": report.agent_type.as_deref().map(|kind| kind.replace('-', "_")),
                "avatar_url": report.avatar, "status": report.status,
            })
        })
        .collect::<Vec<_>>();

    let chat = ChatAccess::human(access.workspace, access.principal.id());
    let readable = chat.readable_channels(None, None).await?;
    let channel_ids = readable
        .iter()
        .map(|channel| channel.id.clone())
        .collect::<Vec<_>>();
    let mut channels = Vec::new();
    for channel in readable {
        if membership(scope, &channel.id, id).await?.is_some() {
            channels.push(json!({"id": channel.id, "name": channel.name, "type": channel.r#type}));
        }
    }

    let rules = grants::grants(scope, id).await?;
    let allowed = |scope_type: &str| {
        rules
            .iter()
            .filter(|grant| grant.scope_type == scope_type && grant.permission == "allow")
            .map(|grant| grant.scope_key.clone())
            .collect::<Vec<_>>()
    };
    let channel_grants = allowed("channel")
        .into_iter()
        .filter(|channel| channel_ids.contains(channel))
        .collect::<Vec<_>>();
    let folders = Documents::for_human(access.workspace, access.principal.id())
        .list(None, false)
        .await?
        .into_iter()
        .filter(|doc| doc.is_folder && doc.parent_id.is_none() && !doc.is_system)
        .map(|doc| json!({"id": doc.id, "title": doc.title}))
        .collect::<Vec<_>>();
    let file_folders = file_tree(files::folders(scope).await?);
    let (total, completed, visible_tasks) = overview_tasks(scope, id, channel_ids).await?;
    let mut recent_tasks = Vec::new();
    for task in visible_tasks {
        let steps = response_steps(scope, task.id).await?;
        recent_tasks.push(json!({
            "id": task.id, "title": task.title, "description": task.description,
            "type": task.r#type, "status": task.status, "step_count": steps.len(),
            "completed_step_count": steps.iter().filter(|step| step.status == "completed").count(),
            "created_at": created_at(task.created_at), "started_at": task.started_at, "completed_at": task.completed_at,
        }));
    }

    let tools = tool_decisions(&rules);
    Ok(json!({
        "identity": identity, "manager": manager, "direct_reports": direct_reports,
        "tools": tools,
        "tool_groups": [{
            "name": "Chat", "description": "Read and reply in the current conversation.",
            "icon": "ph:chat-circle", "is_integration": false, "logo_url": null,
        }],
        "vfs_policy": {
            "interface_enabled": false,
            "summary": ["The Avok runtime has no workspace VFS tool bindings configured."],
            "rows": [],
        },
        "grants": {
            "integration_keys": allowed("integration"),
            "channel_ids": channel_grants,
            "document_folder_ids": allowed("folder"),
            "file_folder_ids": allowed("file_folder"),
        },
        "channels": channels, "document_folders": folders, "file_folders": file_folders,
        "task_counts": {"completed": completed, "total": total},
        "recent_tasks": recent_tasks,
    }))
}

/// Prefer explicit fields in the Markdown prompt, retaining defaults for
/// profiles imported with no identity document.
fn identity_summary(agent: &Agent, markdown: &str) -> Value {
    let mut summary = json!({
        "name": agent.name, "emoji": "🤖",
        "type": agent.agent_type.as_deref().unwrap_or("coder"), "description": "",
    });
    for line in markdown.lines() {
        let line = line.trim().trim_start_matches(['-', '#', '*']).trim();
        if let Some((field, value)) = line.split_once(':') {
            let field = field.trim_matches('*').trim().to_ascii_lowercase();
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            match field.as_str() {
                "name" | "emoji" | "description" => summary[field] = json!(value),
                "type" => summary[field] = json!(value.to_lowercase()),
                "vibe" => summary["description"] = json!(value),
                _ => {}
            }
        }
    }
    summary
}

fn participant_resource(person: Participant) -> Value {
    json!({
        "id": person.id, "name": person.name, "type": person.kind,
        "agent_type": person.agent_type.map(|kind| kind.replace('-', "_")),
        "avatar_url": person.avatar, "status": person.status,
    })
}

fn tool_decisions(rules: &[AgentGrant]) -> Vec<Value> {
    chat_tool_specs().into_iter().map(|spec| {
        let tool = spec.definition;
        let rule = rules.iter().find(|rule| rule.scope_type == "tool" && rule.scope_key == tool.name);
        let enabled = rule.is_none_or(|rule| rule.permission == "allow");
        let requires_approval = enabled && rule.is_some_and(|rule| rule.requires_approval);
        json!({
            "id": tool.name, "name": tool.name.replace('_', " "), "description": tool.description,
            "type": "built_in", "icon": "ph:chat-circle", "app": "chat",
            "is_integration": false, "enabled": enabled, "requires_approval": requires_approval,
        })
    }).collect()
}

/// Build the file picker from authorized rows. Removing children as they are
/// visited prevents a damaged parent link from repeatedly traversing a node.
fn file_tree(rows: Vec<WorkspaceFile>) -> Vec<Value> {
    let mut grouped: BTreeMap<Option<String>, Vec<WorkspaceFile>> = BTreeMap::new();
    for row in rows {
        grouped.entry(row.parent_id.clone()).or_default().push(row);
    }
    fn children(
        grouped: &mut BTreeMap<Option<String>, Vec<WorkspaceFile>>,
        parent: Option<String>,
    ) -> Vec<Value> {
        grouped.remove(&parent).unwrap_or_default().into_iter().map(|folder| {
            let items = children(grouped, Some(folder.id.clone()));
            json!({"id": folder.id, "name": folder.name, "parent_id": folder.parent_id, "children": items})
        }).collect()
    }
    children(&mut grouped, None)
}
