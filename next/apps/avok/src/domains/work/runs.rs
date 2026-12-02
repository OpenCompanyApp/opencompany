//! Work views of durable runs and safely reversible agent changes.

use super::WorkAccess;
use crate::{
    domains::{
        chat::not_found,
        docs::{Documents, Edit, Save, version_token},
        events::{Actor, ActorType, Causality, EventAudience, EventEnvelope, EventLog},
    },
    models::{
        docs,
        runtime::{self, AgentRun},
        work::changes::{self, RunChange},
    },
};
use laravel::{http::StatusCode, str::Uuid};
use serde_json::{Value, json};

/// Resolve a run through both its workspace and its governing conversation.
pub(crate) async fn visible(access: &WorkAccess<'_>, id: Uuid) -> laravel::Result<AgentRun> {
    let run = runtime::find_run(access.scope(), id)
        .await?
        .ok_or_else(not_found)?;
    access.require_visible(run.channel_id.as_deref()).await?;
    // Historical relationships can disagree; do not reveal a newer private task.
    super::tasks::visible(access, run.task_id).await?;
    Ok(run)
}

/// Undo supported change records newest first under the same lock as content
/// and receipt writes. Preserve unknown or changed content as a conflict.
pub(crate) async fn revert(access: &WorkAccess<'_>, run: AgentRun) -> laravel::Result<Value> {
    let scope = access.scope();
    let service = Documents::for_human(access.workspace, access.principal.id());
    let mut reverted = 0u64;
    let mut conflicts = Vec::new();
    for change in changes::pending(scope, run.id).await? {
        let subject = change
            .subject_type
            .rsplit('\\')
            .next()
            .unwrap_or(&change.subject_type);
        let applied = match subject {
            "Document" => match undo_document(scope, &service, &change).await {
                Err(error)
                    if matches!(
                        error.status(),
                        StatusCode::NOT_FOUND
                            | StatusCode::FORBIDDEN
                            | StatusCode::CONFLICT
                            | StatusCode::UNPROCESSABLE_ENTITY
                    ) =>
                {
                    false
                }
                result => result?,
            },
            _ => false,
        };
        if applied {
            changes::mark_reverted(scope, change.id, access.principal.id()).await?;
            reverted += 1;
        } else if matches!(
            change.operation.as_str(),
            "created" | "updated" | "deleted" | "restored"
        ) {
            conflicts.push(json!({
                "subject_type": subject, "subject_id": change.subject_id, "operation": change.operation,
            }));
        }
    }
    let mut event = EventEnvelope::new(
        "run.reverted".parse()?,
        "work".parse()?,
        Actor {
            kind: ActorType::Human,
            id: Some(access.principal.id().parse()?),
        },
        EventAudience::Internal,
    );
    event.run_id = Some(run.id);
    if let Some(id) = run.causality_id {
        event.causality = Causality::from_event(id, u32::try_from(run.causality_depth)?, None);
    }
    event.payload = Some(json!({"reverted":reverted, "conflicts":conflicts.len()}));
    laravel::resolve::<EventLog>()
        .await?
        .append_current(scope, event)
        .await?;
    Ok(json!({"reverted":reverted,"conflicts":conflicts}))
}

/// Use the Docs policy and trash/edit APIs for inverses. A recorded folder
/// removal cannot own children created after the run, so leave it untouched.
async fn undo_document(
    scope: &crate::models::workspace_scope::WorkspaceScope,
    service: &Documents,
    change: &RunChange,
) -> laravel::Result<bool> {
    let id = &change.subject_id;
    if change.operation == "deleted" {
        let row = docs::document(scope, id).await?;
        if row.is_folder || row.deleted_at.is_none() || row.deleted_at != change.created_at {
            return Ok(false);
        }
        service.restore(id).await?;
        return Ok(true);
    }
    let row = service.read(id).await?;
    let snapshot = json!({
        "id":row.id, "workspace_id":row.workspace_id,
        "title":row.title, "content":row.content, "content_format":row.content_format,
        "author_id":row.author_id, "parent_id":row.parent_id, "is_folder":row.is_folder,
        "is_system":row.is_system, "color":row.color, "icon":row.icon,
        "deleted_at":null, "deleted_by":row.deleted_by, "trash_batch_id":row.trash_batch_id,
        "content_token":row.content_token,
    });
    let Some(after) = change.after.as_ref().and_then(Value::as_object) else {
        return Ok(false);
    };
    if after.is_empty()
        || after.iter().any(|(key, value)| {
            !matches!(key.as_str(), "created_at" | "updated_at") && snapshot.get(key) != Some(value)
        })
    {
        return Ok(false);
    }
    match change.operation.as_str() {
        "created" | "restored" if !row.is_folder => {
            service.trash(id).await?;
            Ok(true)
        }
        "updated" => {
            let Some(before) = change.before.as_ref().and_then(Value::as_object) else {
                return Ok(false);
            };
            if before.is_empty() || before.keys().any(|field| !after.contains_key(field)) {
                return Ok(false);
            }
            let Ok(edit) = serde_json::from_value::<Edit>(Value::Object(before.clone())) else {
                return Ok(false);
            };
            Ok(matches!(
                service.edit(id, edit, Some(&version_token(&row))).await?,
                Save::Saved(_)
            ))
        }
        _ => Ok(false),
    }
}
