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

use super::{
    approvals::approval_url,
    mini_app::{Session, workspace_url},
};

const PREVIEW_LIMIT: u64 = 10;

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
        crate::domains::work::trash::require_visible(&session.workspace, &session.human, &row)
            .await?;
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
            "description": work::redact(&row.description), "status": row.effective_status(),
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
    let hidden = crate::domains::work::trash::hidden(&session.workspace, &session.human).await?;
    let pages = repository::page(
        scope,
        &channels,
        repository::ApprovalFilters {
            status: Some("open"),
            hidden: &hidden,
            kind: None,
            search: None,
        },
        PREVIEW_LIMIT,
        None,
    )
    .await?;
    let pending = repository::pending_count(scope, &channels, &hidden).await?;
    let mut items = Vec::new();
    for row in pages.into_items() {
        let requester = workspaces::participant(scope, &row.requester_id)
            .await?
            .map(|person| person.name);
        items.push(json!({"id": row.id, "title": work::redact(&row.title), "type": row.kind,
            "requester": requester, "amount": row.amount.map(|number| number.to_string()), "audit_id": row.id}));
    }
    let (_, slug) = global_tables::telegram_workspace_label(scope).await?;
    let spa = laravel::resolve::<crate::http::handlers::spa::Spa>().await?;
    Ok(approval_list(pending, items, spa.base_path(), &slug))
}

/// Keep the total independent of the bounded preview and link back to the
/// authenticated workspace approval queue using the configured SPA prefix.
fn approval_list(pending: u64, items: Vec<Value>, base_path: &str, slug: &str) -> Value {
    let web_url = workspace_url(base_path, slug, "approvals");
    json!({"type": "approval_list", "pending_count": pending, "items": items, "web_url": web_url})
}

#[cfg(test)]
mod contract {
    use serde_json::json;

    /// Validate the emitted panel against the exact upstream bundle when the
    /// branches merge independently.
    #[test]
    fn approval_projection_matches_the_supplied_bundle() {
        let Some(path) = std::env::var_os("OPENCOMPANY_OPENAPI_TEST_BUNDLE") else {
            return;
        };
        let bundle = std::fs::read_to_string(path).unwrap();
        let spec = serde_json::to_value(oas3::from_yaml(bundle).unwrap()).unwrap();
        let item = json!({"id":"approval-1", "title":"Review request", "type":"action", "requester":null,
            "amount":null, "audit_id":"approval-1"});
        let body = super::approval_list(
            17,
            vec![item; super::PREVIEW_LIMIT as usize],
            "/next",
            "team",
        );
        assert_eq!(body["pending_count"], 17);
        assert_eq!(body["items"].as_array().unwrap().len(), 10);
        assert_eq!(body["web_url"], "/next/w/team/approvals");
        let schema = json!({
            "allOf": [spec["paths"]["/telegram/mini-app/workspaces/{workspace}/panels/{panel}"]["post"]
                ["responses"]["200"]["content"]["application/json"]["schema"]],
            "components": spec["components"],
        });
        let validator = jsonschema::draft202012::options()
            .should_validate_formats(true)
            .build(&schema)
            .unwrap();
        validator.validate(&body).unwrap();
    }
}
