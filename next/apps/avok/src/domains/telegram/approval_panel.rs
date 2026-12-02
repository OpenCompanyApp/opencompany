//! Mini App work previews use the same channel visibility, redaction and
//! approval facts as the Work area. Executable tool arguments stay in Work.

use serde_json::{Value, json};

use crate::{
    domains::{
        chat::{ChatAccess, not_found},
        work::approvals as work,
    },
    models::{global_tables, runtime, work::approvals as repository, workspaces},
};

use super::{approvals::approval_url, mini_app::Session};

/// Build the panel for one visible approval or the current pending page.
pub(super) async fn panel(session: &Session, target: Option<&str>) -> laravel::Result<Value> {
    let scope = session.workspace.scope();
    let access = ChatAccess::human(&session.workspace, &session.human);
    if let Some(id) = target {
        let row = runtime::find_approval(scope, id)
            .await?
            .ok_or_else(not_found)?;
        if let Some(channel) = row.channel_id.as_deref() {
            access.readable_channel(channel).await?;
        }
        let requester = workspaces::participant(scope, &row.requester_id)
            .await?
            .map(|person| person.name);
        let responder = match row.responded_by_id.as_deref() {
            Some(id) => workspaces::participant(scope, id)
                .await?
                .map(|person| person.name),
            None => None,
        };
        let (_, slug) = global_tables::telegram_workspace_label(scope).await?;
        let actions = if work::can_resolve(&session.workspace, &session.human, &row).await? {
            vec!["approve", "reject", "open"]
        } else {
            vec!["open"]
        };
        return Ok(json!({
            "type": "approval_detail", "id": row.id, "title": work::redact(&row.title),
            "description": work::redact(&row.description), "status": row.status,
            "requester": requester, "responded_by": responder, "responded_at": row.responded_at.map(|time| time.to_string()),
            "amount": row.amount.map(|number| number.to_string()), "tool": "Approval",
            "arguments": {}, "audit_id": row.id, "web_url": approval_url(&slug, &row.id).unwrap_or_default(), "actions": actions,
        }));
    }
    let channels = access
        .readable_channels(None, None)
        .await?
        .into_iter()
        .map(|channel| channel.id)
        .collect::<Vec<_>>();
    let pages = repository::page(
        scope,
        &channels,
        repository::ApprovalFilters {
            status: Some("pending"),
            kind: None,
            search: None,
        },
        20,
        None,
    )
    .await?;
    let pending = repository::pending_count(scope, &channels).await?;
    let mut items = Vec::new();
    for row in pages.into_items() {
        let requester = workspaces::participant(scope, &row.requester_id)
            .await?
            .map(|person| person.name);
        items.push(json!({"id": row.id, "title": work::redact(&row.title), "status": row.status,
            "requester": requester, "amount": row.amount.map(|number| number.to_string()), "audit_id": row.id}));
    }
    Ok(json!({"type": "approval_list", "pending_count": pending, "items": items}))
}
