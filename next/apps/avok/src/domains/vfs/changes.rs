//! Poll committed VFS invalidations in log order. Each object is checked
//! through its live or trash mount before disclosing the event to the run.

use opencompany_stream::Cursor;
use serde_json::{Value, json};
use vfs_shell::{PageLimits, ShellError};

use crate::{
    domains::{
        events::{EventAudience, EventRoute},
        workspace_view::WorkspaceView,
    },
    models::workspace_scope::event_store::{self, StoredEvent},
};

use super::{
    Binding,
    agents::AgentsMount,
    docs::DocsMount,
    lists::ListsMount,
    mounts::{Mount, ReadChunk, domain_error},
    tables::TablesMount,
};

/// Use the committed event-log fence as the page high water mark. A drained
/// page still supplies a polling cursor for future commits.
pub(super) async fn page(
    actor: &Binding<'_>,
    path: &str,
    limits: PageLimits,
    state: Option<Value>,
) -> Result<ReadChunk, ShellError> {
    WorkspaceView::for_agent(actor.scope(), actor.agent, actor.represented())
        .await
        .map_err(|error| domain_error(path, error))?;
    let log = event_store::state(actor.scope())
        .await
        .map_err(|error| domain_error(path, error))?;
    let invalid =
        || ShellError::invalid("The change cursor is expired or belongs to another workspace.");
    let mut at = match state {
        Some(state) => {
            serde_json::from_value::<Cursor>(state["after"].clone()).map_err(|_| invalid())?
        }
        None => Cursor::new(log.high.namespace(), log.floor),
    };
    if at.namespace() != log.high.namespace()
        || at.position() < log.floor
        || at.position() > log.high.position()
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    let mut returned = 0;
    let mut scanned = 0;
    'pages: while at.position() < log.high.position()
        && scanned < limits.scanned
        && returned < limits.entries
    {
        let batch = event_store::scan(actor.scope(), at, log.high.position())
            .await
            .map_err(|error| domain_error(path, error))?;
        if batch.state.high.namespace() != at.namespace() || batch.state.floor > at.position() {
            return Err(invalid());
        }
        if batch.rows.is_empty() {
            at = log.high;
            break;
        }
        for row in batch.rows {
            if scanned == limits.scanned || returned == limits.entries {
                break 'pages;
            }
            scanned += 1;
            if let Some(record) = row.event
                && let Some(line) = visible_line(actor, record).await
            {
                let size = line.len().saturating_add(1);
                if size > limits.bytes.saturating_sub(bytes.len()) {
                    if returned == 0 {
                        return Err(ShellError::invalid(
                            "A change-feed record exceeds the byte budget.",
                        ));
                    }
                    break 'pages;
                }
                bytes.extend(line);
                bytes.push(b'\n');
                returned += 1;
            }
            at = Cursor::new(at.namespace(), row.position);
        }
    }
    let state = json!({"after": at});
    Ok(ReadChunk {
        bytes,
        returned,
        next: (at.position() < log.high.position()).then(|| state.clone()),
        poll: Some(state),
    })
}

async fn visible_line(actor: &Binding<'_>, record: StoredEvent) -> Option<Vec<u8>> {
    let event = record.event;
    let audience = match &record.audience {
        EventAudience::Workspace => true,
        EventAudience::Recipient { user_id } => user_id.as_str() == actor.agent,
        _ => false,
    };
    if event.source.as_str() != "vfs" || record.route != Some(EventRoute::Object) || !audience {
        return None;
    }
    let payload = event.payload?;
    let path = payload["canonicalPath"].as_str()?;
    let deleted = event.event_type.as_str().ends_with(".deleted");
    let own_delete = deleted
        && event
            .actor
            .id
            .as_ref()
            .is_some_and(|id| id.as_str() == actor.agent);
    if !own_delete && !visible(actor, path, deleted).await {
        return None;
    }
    // The current run is already disclosed to the caller. Other run IDs
    // require a separate visibility decision.
    let run_id = event
        .run_id
        .as_ref()
        .filter(|id| id.as_str().parse::<laravel::str::Uuid>().ok() == Some(actor.context.run.id));
    serde_json::to_vec(&json!({
        "id": event.id, "occurred_at": event.occurred_at, "type": event.event_type,
        "operation": payload["operation"], "path": path,
        "backend_type": payload["backendType"], "backend_id": payload["backendId"],
        "version": payload["version"], "actor_id": event.actor.id, "run_id": run_id,
    }))
    .ok()
}

async fn visible(actor: &Binding<'_>, path: &str, deleted: bool) -> bool {
    if !super::mounts::valid_path(path) {
        return false;
    }
    if let Some(relative) = path
        .strip_prefix("/docs/by-id/")
        .filter(|id| !id.contains('/'))
    {
        if DocsMount
            .stat(actor, path, &format!("by-id/{relative}"))
            .await
            .is_ok()
        {
            return true;
        }
        if deleted {
            let trash = format!(".trash/{relative}");
            return DocsMount
                .stat(actor, &format!("/docs/{trash}"), &trash)
                .await
                .is_ok();
        }
    }
    if let Some(relative) = path.strip_prefix("/tables/") {
        return TablesMount.stat(actor, path, relative).await.is_ok();
    }
    if let Some(relative) = path.strip_prefix("/lists/") {
        return ListsMount.stat(actor, path, relative).await.is_ok();
    }
    if let Some(relative) = path.strip_prefix("/agents/") {
        return AgentsMount { home: false }
            .stat(actor, path, relative)
            .await
            .is_ok();
    }
    false
}
