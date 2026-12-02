//! Stable agent and prompt-file DTOs shared by HTTP and create replay snapshots.

use laravel::time::Timestamp;
use serde_json::{Value, json};

use crate::models::agents::{Agent, identity::IdentityDoc};

/// Serialize nullable legacy times and always supply a valid required timestamp.
pub(super) fn created_at(timestamp: Option<Timestamp>) -> String {
    timestamp.unwrap_or(Timestamp::UNIX_EPOCH).to_string()
}

/// Expose only v1 profile fields, with the persisted runtime fields made explicit.
pub(crate) fn agent(row: &Agent) -> Value {
    json!({
        "id": row.id,
        "workspace_id": row.workspace_id,
        "name": row.name,
        "avatar_url": row.avatar,
        "agent_type": row.agent_type.as_deref().map(|kind| kind.replace('-', "_")),
        "brain": row.brain,
        "status": row.status,
        "presence": row.presence,
        "current_task": row.current_task,
        "manager_id": row.manager_id,
        "docs_folder_id": row.docs_folder_id,
        "is_ephemeral": row.is_ephemeral,
        "awaiting_approval_id": row.awaiting_approval_id,
        "awaiting_delegation_ids": row.awaiting_delegation_ids.as_ref().and_then(Value::as_array)
            .into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>(),
        "must_wait_for_approval": row.must_wait_for_approval,
        "last_seen_at": row.last_seen_at,
        "sleeping_until": row.sleeping_until,
        "sleeping_reason": row.sleeping_reason,
        "bootstrapped_at": row.bootstrapped_at,
        "has_computer": false,
        "created_at": created_at(row.created_at),
    })
}

/// Render one of the known prompt documents without its internal folder metadata.
pub(crate) fn file(doc: IdentityDoc) -> Value {
    json!({
        "id": doc.id,
        "kind": doc.title.trim_end_matches(".md").to_ascii_lowercase(),
        "title": doc.title,
        "content": doc.content,
        "updated_at": created_at(doc.updated_at),
    })
}
