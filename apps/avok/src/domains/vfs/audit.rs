//! Translate VFS operation evidence to the workspace event log. File contents,
//! command text, and raw arguments are never copied into audit data.

use std::{collections::BTreeSet, time::Instant};

use serde_json::json;
use sha2::{Digest, Sha256};
use vfs_shell::{Entry, ShellError};

use crate::{
    domains::events::{Actor, ActorType, Causality, EventAudience, EventEnvelope, EventLog},
    models::workspace_scope::WorkspaceScope,
};

use super::Binding;

/// One trusted call's operation records. Successful reads are coalesced by
/// operation and path within the call, while failures are recorded separately.
#[derive(Default)]
pub(super) struct Audit {
    seen: BTreeSet<(String, String)>,
    events: Vec<EventEnvelope>,
}

impl Audit {
    pub(super) fn record(
        &mut self,
        actor: &Binding<'_>,
        operation: &str,
        path: &str,
        elapsed_from: Instant,
        details: Result<Option<&Entry>, &ShellError>,
    ) -> laravel::Result<()> {
        if details.is_ok() && !self.seen.insert((operation.to_owned(), path.to_owned())) {
            return Ok(());
        }
        let entry = details.as_ref().ok().copied().flatten();
        let error = details.err();
        let denied = error.is_some_and(|e| e.code == "permission_denied");
        let (kind, effect) = if operation.starts_with("vfs_") {
            ("vfs.tool_call", None)
        } else if denied {
            ("vfs.denied", Some("read"))
        } else {
            ("vfs.read", Some("read"))
        };
        let mut event = EventEnvelope::new(
            kind.parse()?,
            "vfs".parse()?,
            Actor {
                kind: ActorType::Agent,
                id: Some(actor.agent.parse()?),
            },
            EventAudience::Internal,
        );
        let run = actor.context.run;
        event.run_id = Some(run.id);
        if effect == Some("read") && error.is_none() {
            let input = json!([actor.scope().id(), actor.agent, run.id, operation, path]);
            event.idempotency_key = Some(format!(
                "vfs:read:{}",
                hex::encode(Sha256::digest(input.to_string()))
            ));
        }

        event.causality = Causality::from_event(
            run.causality_id.unwrap_or(run.id),
            u32::try_from(run.causality_depth).unwrap_or_default(),
            None,
        );
        let canonical = entry.and_then(|entry| entry.canonical_path.as_deref());
        event.subject = Some(canonical.unwrap_or(path).chars().take(500).collect());
        event.payload = Some(json!({
            "subject": {
                "path": canonical.unwrap_or(path),
                "backend_type": entry.and_then(|entry| entry.metadata.get("backend_type")),
                "backend_id": entry.and_then(|entry| entry.metadata.get("backend_id")),
            },
            "surface": actor.context.audit_surface(),
            "run_id": run.id,
            "on_behalf_of": actor.represented(),
            "operation": operation,
            "effect": effect,
            "decision": if denied { "denied" } else { "allowed" },
            "approval_id": null,
            "action_class": effect.map(|_| "read"),
            "before_version": null,
            "after_version": null,
            "error_code": error.map(|e| e.code),
            "duration_ms": elapsed_from.elapsed().as_millis().min(u128::from(u32::MAX)) as u32,
        }));
        self.events.push(event);
        Ok(())
    }

    /// Append the bounded call's audit in a single transaction using the
    /// configured event log. The caller must propagate an append failure.
    pub(super) async fn flush(self, scope: &WorkspaceScope, log: EventLog) -> laravel::Result<()> {
        WorkspaceScope::transaction(|| {
            Box::pin(async move {
                for event in self.events {
                    log.append_current(scope, event).await?;
                }
                Ok(())
            })
        })
        .await
    }
}

impl Audit {
    /// Record denied or failed writes after the mutation savepoint is rolled back.
    pub(super) fn failure(
        &mut self,
        actor: &Binding<'_>,
        operation: &str,
        path: &str,
        start: Instant,
        class: Option<&str>,
        error: &ShellError,
    ) -> laravel::Result<()> {
        let denied = error.code == "permission_denied";
        let kind = if denied {
            "vfs.denied"
        } else {
            "vfs.operation.failed"
        };
        let mut event = write_event(actor, kind, path)?;
        event.payload = Some(json!({
            "subject": {"path": path, "backend_type": null, "backend_id": null},
            "surface": actor.context.audit_surface(), "run_id": actor.context.run.id,
            "on_behalf_of": actor.represented(), "operation": operation,
            "effect": if operation == "remove" {"destructive"} else {"write"},
            "decision": if denied {"denied"} else {"allowed"},
            "approval_id": null, "action_class": class,
            "before_version": null, "after_version": null,
            "error_code": error.code, "duration_ms": start.elapsed().as_millis() as u64,
        }));
        self.events.push(event);
        Ok(())
    }
}

/// Committed document mutations use the stream gateway's object-change lane.
/// The public payload contains canonical IDs only, as an invalidation signal.
pub(super) fn mutation(
    actor: &Binding<'_>,
    operation: &str,
    path: &str,
    class: &str,
    start: Instant,
    before: Option<&Entry>,
    changed: &super::mounts::Changed,
) -> laravel::Result<EventEnvelope> {
    let entry = &changed.entry;
    let noun = if entry.kind == vfs_shell::FileKind::Directory {
        "directory"
    } else if matches!(
        entry
            .metadata
            .get("backend_type")
            .and_then(serde_json::Value::as_str),
        Some("data_table_row" | "list_item" | "task")
    ) {
        "record"
    } else {
        "file"
    };
    let verb = match changed.status {
        "trashed" => "deleted",
        "updated" if noun == "file" => "written",
        "unchanged" if noun == "directory" => "created",
        "unchanged" => "written",
        other => other,
    };
    let kind = format!("vfs.{noun}.{verb}");
    let canonical = entry.canonical_path.as_deref();
    let mut event = write_event(actor, &kind, canonical.unwrap_or(path))?;
    let backend_type = entry.metadata.get("backend_type");
    let backend_id = entry.metadata.get("backend_id");
    event.payload = Some(json!({
        "subject": {"path": canonical.unwrap_or(path), "backend_type": backend_type, "backend_id": backend_id},
        "surface": actor.context.audit_surface(), "run_id": actor.context.run.id,
        "on_behalf_of": actor.represented(), "operation": operation,
        "effect": if operation == "remove" {"destructive"} else {"write"},
        "decision": "allowed", "approval_id": null, "action_class": class,
        "before_version": before.and_then(|entry| entry.version.as_deref()),
        "after_version": entry.version, "duration_ms": start.elapsed().as_millis() as u64,
    }));
    if changed.status != "unchanged" {
        // Agent-area canonical paths can contain private note names. Only
        // the writing agent receives this invalidation.
        event.audience = match backend_type.and_then(serde_json::Value::as_str) {
            Some("agent_document") => EventAudience::Recipient {
                user_id: actor.agent.parse()?,
            },
            Some("task") => match entry
                .metadata
                .get("channel_id")
                .and_then(serde_json::Value::as_str)
            {
                Some(id) => EventAudience::Channel {
                    channel_id: id.parse()?,
                },
                None => EventAudience::Workspace,
            },
            _ => EventAudience::Workspace,
        };
        event.route = Some(crate::domains::events::EventRoute::Object);
        event.public_payload = Some(json!({
            "type": kind, "operation": operation,
            "canonicalPath": canonical.filter(|path| path.contains("/by-id/") || path.starts_with("/lists/.trash/")),
            "backendType": backend_type, "backendId": backend_id, "version": entry.version,
            "actorId": actor.agent, "occurredAt": laravel::time::Timestamp::now(),
        }));
    }
    Ok(event)
}

/// One receipt for the applied shell bundle. Object invalidations each carry
/// this ID, and the summary is written in the same commit as the objects.
pub(super) fn change_set(
    actor: &Binding<'_>,
    id: laravel::str::Uuid,
    count: usize,
) -> laravel::Result<EventEnvelope> {
    let mut event = write_event(actor, "vfs.change_set.applied", &id.to_string())?;
    event.payload = Some(json!({"change_set_id": id, "mutation_count": count}));
    Ok(event)
}

fn write_event(actor: &Binding<'_>, kind: &str, subject: &str) -> laravel::Result<EventEnvelope> {
    let run = actor.context.run;
    let mut event = EventEnvelope::new(
        kind.parse()?,
        "vfs".parse()?,
        Actor {
            kind: ActorType::Agent,
            id: Some(actor.agent.parse()?),
        },
        EventAudience::Internal,
    );
    event.subject = Some(subject.chars().take(500).collect());
    event.run_id = Some(run.id);
    event.causality = Causality::from_event(
        run.causality_id.unwrap_or(run.id),
        u32::try_from(run.causality_depth).unwrap_or_default(),
        None,
    );
    Ok(event)
}

/// Record the decision even when the guarded tool never enters the mount.
pub(super) async fn tool_gate(
    context: &crate::domains::runtime::tools::ToolContext<'_>,
    log: EventLog,
    call: &opencompany_ai::ToolCall,
    class: opencompany_authz::policy::ActionClass,
    notice: crate::domains::runtime::tools::GateNotice,
) -> laravel::Result<()> {
    use crate::domains::runtime::tools::GateNotice;
    let actor =
        Binding::new(context, log, false).map_err(|error| laravel::Error::new(422, error))?;
    let path = call.arguments["path"]
        .as_str()
        .filter(|path| path.len() <= 4096 && !path.contains('\0'))
        .map(|path| vfs_shell::normalize_path(path, "/"));
    let (kind, decision, id, reason) = match notice {
        GateNotice::Denied(reason) => ("vfs.denied", "denied", None, reason),
        GateNotice::Pending(id) => (
            "vfs.approval_requested",
            "approval_required",
            Some(id),
            "approval_required",
        ),
    };
    let mut event = write_event(&actor, kind, path.as_deref().unwrap_or("/"))?;
    event.idempotency_key = id.map(|id| format!("vfs:approval:{id}"));
    event.payload = Some(json!({
        "subject": {"path": path, "backend_type": null, "backend_id": null},
        "surface": context.audit_surface(), "run_id": context.run.id, "on_behalf_of": context.on_behalf_of,
        "operation": call.name, "decision": decision, "approval_id": id, "action_class": class.as_str(),
        "before_version": null, "after_version": null, "error_code": reason,
        "effect": match class {
            opencompany_authz::policy::ActionClass::Read => "read",
            opencompany_authz::policy::ActionClass::Delete => "destructive",
            _ => "write",
        },
    }));
    WorkspaceScope::transaction(|| {
        Box::pin(async move {
            log.append_current(context.scope, event).await?;
            Ok(())
        })
    })
    .await
}
