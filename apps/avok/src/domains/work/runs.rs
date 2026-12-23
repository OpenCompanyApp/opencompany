//! Work views of durable runs and safely reversible agent changes.

use super::{WorkAccess, timestamp};
use crate::{
    domains::{
        chat::not_found,
        docs::{Documents, Edit, Save, run_changes, version_token},
        events::{Actor, ActorType, Causality, EventAudience, EventEnvelope, EventLog, EventRoute},
        tables_lists::{self, Editor},
    },
    http::api_v1::{ErrorCode, problem},
    models::{
        changes::{ChangeRecord, repository as changes},
        docs,
        runtime::{self, AgentRun},
        tables::repository as tables,
        work::tasks::list_item,
    },
};
use laravel::{http::StatusCode, str::Uuid};
use opencompany_authz::policy::{Capability, Role, has};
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

/// Resolve a run its caller may undo. Everyone who can see the run may read it,
/// but only the human it acted for, the owner and admins may take its work back.
pub(crate) async fn revertible(access: &WorkAccess<'_>, id: Uuid) -> laravel::Result<AgentRun> {
    let run = visible(access, id).await?;
    if may_revert(access, &run) {
        return Ok(run);
    }
    Err(problem(
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        "Only the person this run acted for, the owner or an admin can undo it.",
    ))
}

fn may_revert(access: &WorkAccess<'_>, run: &AgentRun) -> bool {
    let role = access.workspace.role();
    has(role, Capability::WorkspaceWrite)
        && access.principal.require_scope("workspace.write").is_ok()
        && (role.is_some_and(Role::is_admin)
            || run.on_behalf_of_user_id.as_deref() == Some(access.principal.id()))
}

/// Public run status excludes lease state, journal and represented principal.
/// The change count tells this caller whether there is anything to undo.
pub(crate) async fn resource(access: &WorkAccess<'_>, run: &AgentRun) -> laravel::Result<Value> {
    let undoable = if may_revert(access, run) {
        changes::pending_count(access.scope(), run.id).await?
    } else {
        0
    };
    Ok(json!({
        "id": run.id, "task_id": run.task_id, "agent_id": run.agent_id, "channel_id": run.channel_id,
        "kind": run.kind, "status": run.status, "attempt_count": run.attempt_count, "max_attempts": run.max_attempts,
        "created_at": timestamp(run.created_at), "updated_at": timestamp(run.updated_at),
        "started_at": timestamp(run.started_at), "finished_at": timestamp(run.finished_at),
        "cancel_requested_at": timestamp(run.cancel_requested_at), "heartbeat_at": timestamp(run.heartbeat_at),
        "undoable_changes": undoable,
    }))
}

/// Undo supported change records newest first under the same lock as content
/// and receipt writes. Preserve unknown or changed content as a conflict.
pub(crate) async fn revert(access: &WorkAccess<'_>, run: AgentRun) -> laravel::Result<Value> {
    let scope = access.scope();
    scope
        .serialize(async || Box::pin(revert_locked(access, run)).await)
        .await
}

async fn revert_locked(access: &WorkAccess<'_>, run: AgentRun) -> laravel::Result<Value> {
    let scope = access.scope();
    let service = Documents::for_human(access.workspace, access.principal.id());
    let log = laravel::resolve::<EventLog>().await?;
    let editor = Editor::human(access.workspace, access.principal.id(), &log);
    tables_lists::revert::lock_run_tables(scope, run.id).await?;
    let list_table = tables_lists::revert::revert_records(&editor, run.id).await?;
    let mut reverted = list_table.reverted;
    let mut conflicts = Vec::new();
    for left in list_table.conflicts {
        conflicts.push(
            conflict(
                access,
                &service,
                left.subject_type,
                &left.subject_id,
                &left.operation,
            )
            .await?,
        );
    }
    let mut inverse_chain = run_changes::InverseChain::default();
    for candidate in changes::pending(
        scope,
        run.id,
        &[r"App\Models\Document", run_changes::SUBJECT],
    )
    .await?
    {
        let Some(change) = changes::lock(scope, candidate.id).await? else {
            continue;
        };
        if change.reverted_at.is_some() {
            continue;
        }
        let subject = change
            .subject_type
            .rsplit('\\')
            .next()
            .unwrap_or(&change.subject_type);
        let applied = match subject {
            "Document" => {
                match undo_for_subject(scope, &service, &change, &mut inverse_chain).await {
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
                }
            }
            _ => false,
        };
        if applied {
            changes::stamp(scope, change.id, access.principal.id(), tables_lists::now()).await?;
            reverted += 1;
        } else if matches!(
            change.operation.as_str(),
            "created" | "updated" | "deleted" | "restored"
        ) {
            conflicts.push(
                conflict(
                    access,
                    &service,
                    subject,
                    &change.subject_id,
                    &change.operation,
                )
                .await?,
            );
        }
    }
    let audience = match run.channel_id.as_deref() {
        Some(id) => EventAudience::Channel {
            channel_id: id.parse()?,
        },
        None => EventAudience::Workspace,
    };
    let mut event = EventEnvelope::new(
        "run.reverted".parse()?,
        "work".parse()?,
        Actor {
            kind: ActorType::Human,
            id: Some(access.principal.id().parse()?),
        },
        audience,
    );
    event.run_id = Some(run.id);
    event.route = Some(EventRoute::Run {
        run_id: run.id.to_string().parse()?,
    });
    if let Some(id) = run.causality_id {
        event.causality = Causality::from_event(id, u32::try_from(run.causality_depth)?, None);
    }
    event.payload = Some(json!({"reverted":reverted, "conflicts":conflicts.len()}));
    event.public_payload = event.payload.clone();
    log.append_current(scope, event).await?;
    Ok(json!({"reverted":reverted,"conflicts":conflicts}))
}

/// Name a change that stays in place, so a person can find it. The name is null
/// when the subject is gone or the caller may not read it.
async fn conflict(
    access: &WorkAccess<'_>,
    service: &Documents,
    subject: &str,
    id: &str,
    operation: &str,
) -> laravel::Result<Value> {
    let scope = access.scope();
    let mut table = None;
    let title = match subject {
        "Document" => readable(Box::pin(service.read(id)).await)?.map(|row| row.title),
        "ListItem" => match list_item(scope, id).await? {
            Some(item) => readable(access.require_visible(item.channel_id.as_deref()).await)?
                .map(|()| item.title),
            None => None,
        },
        "DataTableRow" => {
            let row = match Uuid::parse_str(id) {
                Ok(id) => tables::revert_target(scope, id).await?,
                Err(_) => None,
            };
            match row {
                Some(row) => {
                    readable(tables::live_table(scope, row.table_id).await)?.map(|found| {
                        table = Some(found.id);
                        found.name
                    })
                }
                None => None,
            }
        }
        _ => None,
    };
    Ok(json!({
        "subject_type": subject, "subject_id": id, "operation": operation,
        "title": title, "table_id": table,
    }))
}

/// Treat a missing or forbidden subject as unnamed and keep other failures.
fn readable<T>(result: laravel::Result<T>) -> laravel::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if matches!(
                error.status(),
                StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

async fn undo_for_subject(
    scope: &crate::models::workspace_scope::WorkspaceScope,
    service: &Documents,
    record: &ChangeRecord,
    chain: &mut run_changes::InverseChain,
) -> laravel::Result<bool> {
    if record.subject_type == run_changes::SUBJECT {
        crate::models::workspace_scope::WorkspaceScope::transaction(|| {
            Box::pin(service.undo_shell_change(record, chain))
        })
        .await
    } else {
        Box::pin(undo_document(scope, service, record)).await
    }
}

/// Use the Docs policy and trash/edit APIs for inverses. A recorded folder
/// removal cannot own children created after the run, so leave it untouched.
async fn undo_document(
    scope: &crate::models::workspace_scope::WorkspaceScope,
    service: &Documents,
    change: &ChangeRecord,
) -> laravel::Result<bool> {
    let id = &change.subject_id;
    if change.operation == "deleted" {
        let row = docs::document(scope, id).await?;
        if row.is_folder
            || row.deleted_at.is_none()
            || row.deleted_at.map(|timestamp| {
                timestamp
                    .to_zoned_datetime(laravel::time::tz::TimeZone::UTC)
                    .datetime()
            }) != change.created_on
        {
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
