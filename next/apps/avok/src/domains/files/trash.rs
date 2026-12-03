//! Governed Files trash. A committed purge claim prevents restore after a
//! partial object-store failure. Independent trash batches retain their bytes.

use std::collections::BTreeSet;

use laravel::{http::StatusCode, str::Uuid, time::Timestamp};
use opencompany_authz::{
    Effect,
    policy::{ActionClass, preset_gate},
};
use serde_json::json;

use crate::{
    config::files::FileSettings,
    domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog},
    http::{
        api_v1::{ErrorCode, problem},
        auth::{AuthorizationLedger, AuthorizedWorkspace, Principal},
    },
    models::{files as rows, files::WorkspaceFile, workspace_scope::WorkspaceScope},
};

use super::{conflict, file_disk, item, mutate, name_conflict, storage_failed, valid_id};

/// Current independent batch root, including historical single-file trash.
pub(crate) fn is_root(row: &WorkspaceFile) -> bool {
    row.trash_batch_id.is_none() || original_name(row).is_some()
}

/// The pre-trash name is retained for listing and conflict-aware restore.
pub(crate) fn original_name(row: &WorkspaceFile) -> Option<&str> {
    row.metadata
        .as_ref()?
        .pointer("/trash/original_name")?
        .as_str()
}

/// Resolve a trashed file only when it is itself a restorable root.
pub(crate) async fn root(scope: &WorkspaceScope, id: &str) -> laravel::Result<WorkspaceFile> {
    if !valid_id(id) {
        return Err(laravel::abort(404));
    }
    rows::item(scope, id, true)
        .await?
        .filter(is_root)
        .ok_or_else(|| laravel::abort(404))
}

/// Enforce the preset after route authorization and resource lookup. Write the
/// decision before taking a hierarchy lock so denied actions remain auditable.
pub(crate) async fn gate(
    workspace: &AuthorizedWorkspace,
    actor: &Principal,
    id: &str,
    operation: &str,
    class: ActionClass,
) -> laravel::Result<()> {
    use opencompany_authz::ledger::{EntryKind, LedgerEntry};
    let scope = workspace.scope();
    let mut facts = workspace.facts().clone();
    facts.resource = Some(opencompany_authz::facts::Resource {
        id: id.into(),
        workspace_id: Some(scope.id().to_string()),
        kind: opencompany_authz::facts::ResourceKind::Unknown,
    });
    let decision = opencompany_authz::decide(
        &opencompany_authz::Request {
            actor: Some(actor.id().into()),
            workspace: Some(scope.id().to_string()),
            action: "workspace.write".into(),
            ..Default::default()
        },
        &facts,
    );
    let mut effect = decision.effect;
    let mut reason = decision.reason_code;
    if effect == Effect::Allow {
        effect = preset_gate(class, facts.workspace.preset);
        reason = if effect == Effect::Allow {
            "preset_allows"
        } else {
            "approval_required"
        };
    }
    if effect != Effect::Allow || operation == "purge" {
        AuthorizationLedger::record(
            scope,
            LedgerEntry {
                workspace_id: scope.id().to_string(),
                sequence: 0,
                kind: EntryKind::Decision,
                action: format!("trash.{operation}"),
                effect,
                reason_code: reason.into(),
                reason: Some(decision.reason.clone()),
                actor_type: actor.identity().kind().as_str().into(),
                actor_id: Some(actor.id().into()),
                on_behalf_of_id: None,
                resource_type: Some("file".into()),
                resource_id: Some(id.into()),
                policy_version: decision.policy_version.into(),
                policy_hash: opencompany_authz::policy_hash()?,
                correlation_id: None,
                run_id: None,
                details: json!({"trash_operation": operation}),
                trace: Some(decision.trace),
                occurred_at: Timestamp::now().to_string(),
            },
        )
        .await?;
    }
    if effect == Effect::Allow {
        Ok(())
    } else {
        Err(problem(
            StatusCode::FORBIDDEN,
            ErrorCode::AuthorizationReason(reason.to_owned()),
            if effect == Effect::ApprovalRequired {
                "This workspace requires approval for this trash operation.".to_owned()
            } else {
                decision.reason
            },
        ))
    }
}

async fn event(
    log: &EventLog,
    scope: &WorkspaceScope,
    actor: Option<&str>,
    operation: &str,
    id: &str,
) -> laravel::Result<()> {
    let bad_id = || laravel::Error::msg("Invalid Files event identifier.");
    let mut event = EventEnvelope::new(
        format!("file.{operation}").parse().map_err(|_| bad_id())?,
        "workspace_trash".parse().map_err(|_| bad_id())?,
        Actor {
            kind: if actor.is_some() {
                ActorType::Human
            } else {
                ActorType::System
            },
            id: actor.map(str::parse).transpose().map_err(|_| bad_id())?,
        },
        if actor.is_some() {
            EventAudience::Workspace
        } else {
            EventAudience::Internal
        },
    );
    event.subject = Some(id.to_owned());
    event.public_payload = actor.map(|_| json!({"file_id": id}));
    log.append_current(scope, event).await?;
    Ok(())
}

async fn batch(
    scope: &WorkspaceScope,
    first: WorkspaceFile,
    live: bool,
) -> laravel::Result<Vec<WorkspaceFile>> {
    let mut identifiers = BTreeSet::from([first.id.clone()]);
    let mark = first.trash_batch_id.clone();
    let mut rows = vec![first];
    let mut index = 0;
    while index < rows.len() && (live || mark.is_some()) {
        for child in rows::children(scope, &rows[index].id).await? {
            let member = if live {
                child.deleted_at.is_none()
            } else {
                child.deleted_at.is_some() && child.trash_batch_id == mark
            };
            if member && identifiers.insert(child.id.clone()) {
                if child.chat_attachment_only || child.document_attachment_only {
                    return Err(conflict(
                        "A folder contains an entry outside the Files tree.",
                    ));
                }
                rows.push(child);
            }
        }
        index += 1;
    }
    Ok(rows)
}

/// Enumerate a live subtree inside the scoped Files repository. VFS checks
/// every row's grant before staging and again under the hierarchy lock.
pub(crate) async fn live_tree(
    scope: &WorkspaceScope,
    first: WorkspaceFile,
) -> laravel::Result<Vec<WorkspaceFile>> {
    batch(scope, first, true).await
}

/// Move a live file or folder tree to trash as a single transaction.
pub(crate) async fn move_to_trash(
    scope: &WorkspaceScope,
    log: &EventLog,
    actor: &str,
    id: &str,
) -> laravel::Result<()> {
    move_to_trash_inner(scope, log, actor, id, true).await
}

/// Publish a checked VFS deletion. The caller emits the agent-attributed
/// mutation receipt inside the same workspace transaction.
pub(crate) async fn move_to_trash_as_agent(
    scope: &WorkspaceScope,
    log: &EventLog,
    actor: &str,
    id: &str,
) -> laravel::Result<()> {
    move_to_trash_inner(scope, log, actor, id, false).await
}

async fn move_to_trash_inner(
    scope: &WorkspaceScope,
    log: &EventLog,
    actor: &str,
    id: &str,
    human: bool,
) -> laravel::Result<()> {
    mutate(scope, || async {
        let first = item(scope, id, None).await?;
        let mut metadata = first
            .metadata
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        metadata.insert(
            "trash".into(),
            json!({"original_name": first.name, "original_parent_id": first.parent_id}),
        );
        // Preserve the original slot for restore. The suffix also works on
        // older installations whose uniqueness index includes trash rows.
        let suffix = format!(".trashed-{}", Uuid::new_v4().simple());
        let name: String = first.name.chars().take(255 - suffix.len()).collect();
        rows::rename_trash(
            scope,
            id,
            &format!("{name}{suffix}"),
            serde_json::Value::Object(metadata),
        )
        .await?;
        let batch_id = Uuid::new_v4().to_string();
        let now = Timestamp::now();
        for row in batch(scope, first, true).await? {
            rows::batch_trash(scope, &row.id, actor, &batch_id, now).await?;
        }
        if human {
            event(log, scope, Some(actor), "delete", id).await?;
        }
        Ok(())
    })
    .await
}

/// Restore only the named batch. A purged original parent falls back to root.
pub(crate) async fn restore(
    scope: &WorkspaceScope,
    log: &EventLog,
    actor: &str,
    id: &str,
) -> laravel::Result<()> {
    mutate(scope, || async {
        let first = root(scope, id).await?;
        if first.purge_started_at.is_some() {
            return Err(conflict("Permanent removal has started for this entry."));
        }
        let name = original_name(&first).unwrap_or(&first.name);
        let original_parent = first
            .metadata
            .as_ref()
            .and_then(|value| value.pointer("/trash/original_parent_id"))
            .and_then(serde_json::Value::as_str)
            .or(first.parent_id.as_deref());
        let parent = if let Some(parent) = original_parent {
            if rows::item(scope, parent, true).await?.is_some() {
                return Err(conflict("The destination folder is unavailable."));
            }
            rows::item(scope, parent, false)
                .await?
                .filter(|row| row.is_folder)
                .map(|row| row.id)
        } else {
            None
        };
        if rows::sibling(scope, parent.as_deref(), name)
            .await?
            .is_some()
        {
            return Err(name_conflict());
        }
        let mut metadata = first
            .metadata
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        metadata.remove("trash");
        rows::restore_root(
            scope,
            id,
            name,
            parent,
            (!metadata.is_empty()).then_some(serde_json::Value::Object(metadata)),
        )
        .await?;
        for row in batch(scope, first, false).await? {
            rows::clear_trash(scope, &row.id).await?;
        }
        event(log, scope, Some(actor), "restore", id).await
    })
    .await
}

async fn detach_independent(
    scope: &WorkspaceScope,
    batch: &[WorkspaceFile],
) -> laravel::Result<()> {
    let ids: BTreeSet<_> = batch.iter().map(|row| row.id.as_str()).collect();
    for row in batch {
        for child in rows::children(scope, &row.id).await? {
            if ids.contains(child.id.as_str()) {
                continue;
            }
            if child.deleted_at.is_none() {
                return Err(conflict(
                    "The folder contains entries outside its trash batch.",
                ));
            }
            rows::detach(scope, &child.id).await?;
        }
    }
    Ok(())
}

/// Number of entries in exactly this independent deletion batch.
pub(crate) async fn count_purge_items(
    scope: &WorkspaceScope,
    root: WorkspaceFile,
) -> laravel::Result<u32> {
    Ok(u32::try_from(batch(scope, root, false).await?.len())?)
}

pub(crate) async fn claim(scope: &WorkspaceScope, first: WorkspaceFile) -> laravel::Result<()> {
    if first.purge_started_at.is_none() {
        let id = first.id.clone();
        let batch = batch(scope, first, false).await?;
        detach_independent(scope, &batch).await?;
        rows::mark_purge(scope, &id).await?;
    }
    Ok(())
}

pub(crate) async fn finish_purge(
    scope: &WorkspaceScope,
    log: &EventLog,
    settings: &FileSettings,
    actor: Option<&str>,
    id: &str,
) -> laravel::Result<()> {
    mutate(scope, || async {
        let Some(first) = rows::any_trashed(scope, id)
            .await?
            .filter(is_root)
            .filter(|file| file.purge_started_at.is_some())
        else {
            // Another authorized attempt completed this exact claimed purge.
            return Ok(());
        };
        let batch = batch(scope, first, false).await?;
        detach_independent(scope, &batch).await?;
        for file in batch {
            if file.is_folder {
                continue;
            }
            let mut paths: BTreeSet<_> = file.storage_path.iter().cloned().collect();
            for version in rows::versions(scope, &file.id).await? {
                if version.encoding == "storage" {
                    paths.insert(version.content);
                }
            }
            if !paths.is_empty() {
                let disk = file_disk(scope, settings, &file).await?;
                for path in paths {
                    super::validate_key(scope, &path)?;
                    laravel::storage::Disk::delete(&disk, &path)
                        .await
                        .map_err(|_| storage_failed())?;
                }
            }
        }
        rows::delete_item(scope, id).await?;
        if actor.is_none() {
            crate::domains::work::purge::record_purge(scope, "file", id, None, None, None).await?;
        }
        event(log, scope, actor, "purge", id).await
    })
    .await
}

/// Run the 30-day Files retention sweep and retire expired idempotency receipts.
/// Presets allowing automatic purge are rechecked with age during the claim.
pub(crate) async fn sweep(log: &EventLog, settings: &FileSettings) -> laravel::Result<()> {
    let cutoff =
        Timestamp::now().checked_sub(laravel::time::SignedDuration::from_secs(30 * 86_400))?;
    let mut after = String::new();
    let mut failed = false;
    loop {
        let page = rows::expired(cutoff, &after).await?;
        if page.is_empty() {
            break;
        }
        for (workspace, id) in page {
            let scope = WorkspaceScope::new(workspace);
            if purge_expired(&scope, log, settings, &id, cutoff)
                .await
                .is_err()
            {
                failed = true;
            }
            after = id;
        }
    }
    crate::models::api_replays::prune_expired().await?;
    if failed {
        return Err(storage_failed());
    }
    Ok(())
}

async fn purge_expired(
    scope: &WorkspaceScope,
    log: &EventLog,
    settings: &FileSettings,
    id: &str,
    cutoff: Timestamp,
) -> laravel::Result<()> {
    let claimed = scope
        .serialize(async || {
            mutate(scope, || async {
                let Some(first) =
                    rows::any_trashed(scope, id)
                        .await?
                        .filter(is_root)
                        .filter(|row| {
                            row.deleted_at
                                .is_some_and(|deleted_at| deleted_at <= cutoff)
                        })
                else {
                    return Ok(false);
                };
                if preset_gate(ActionClass::Purge, rows::preset(scope).await?) != Effect::Allow {
                    return Ok(false);
                }
                // A Work-owned claim can resume only through its approved decision.
                if first.purge_started_at.is_some() && first.purge_approval_id.is_some() {
                    return Ok(false);
                }
                rows::set_purge_approval(scope, id, None).await?;
                claim(scope, first).await?;
                Ok(true)
            })
            .await
        })
        .await?;
    if claimed {
        finish_purge(scope, log, settings, None, id).await?;
    }
    Ok(())
}
