//! Activity is a permission-filtered view of the workspace event log.

use axum::extract::{Query, rejection::QueryRejection};
use laravel::{
    http::Json,
    time::{Timestamp, civil::Date},
};
use serde::Deserialize;
use serde_json::Value;

use crate::{
    domains::{
        chat::{invalid, not_found},
        work::{WorkAccess, activity},
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
        handlers::api_v1::chat::pagination,
    },
    models::{work::activity as repository, workspaces::participant},
};

use super::{Page, one_of, parse_query, valid_text};

#[derive(Deserialize)]
pub(crate) struct List {
    #[serde(flatten)]
    page: Page,
    #[serde(rename = "type")]
    kind: Option<String>,
    actor_id: Option<String>,
    since: Option<String>,
}

/// Query the log by actual occurrence time and immutable event ID.
pub(crate) async fn index(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    input: Result<Query<List>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let input = parse_query(input)?;
    let limit = input.page.limit()?;
    let cursor = input.page.cursor.as_deref();
    pagination::validate_time_key_cursor(cursor, "workspace_events", "occurred_at", true)?;
    let kind = input
        .kind
        .as_deref()
        .map(|kind| {
            one_of(
                kind,
                "type",
                &[
                    "message",
                    "task_completed",
                    "task_started",
                    "task_failed",
                    "approval_needed",
                    "approval_granted",
                    "approval_rejected",
                    "agent_spawned",
                ],
            )
        })
        .transpose()?;
    let since = input
        .since
        .as_deref()
        .map(|date| {
            if date.len() != 10 || date.parse::<Date>().is_err() {
                return Err(invalid(
                    "since",
                    "Expected a UTC date in YYYY-MM-DD format.",
                ));
            }
            format!("{date}T00:00:00Z")
                .parse::<Timestamp>()
                .map_err(|_| invalid("since", "Invalid date."))
        })
        .transpose()?;
    let access = WorkAccess::new(&workspace, &principal);
    if let Some(id) = input.actor_id.as_deref() {
        if !valid_text(id, 255) {
            return Err(invalid("actor_id", "Invalid actor ID."));
        }
        if participant(access.scope(), id).await?.is_none() {
            return Err(not_found());
        }
    }
    let readable = access.readable().await?;
    let page = repository::page(
        access.scope(),
        principal.id(),
        &readable,
        repository::Filters {
            kind,
            actor: input.actor_id.as_deref(),
            since,
            hidden_approvals: &crate::domains::work::trash::hidden(&workspace, principal.id())
                .await?,
        },
        limit,
    )
    .cursor(cursor)
    .await?;
    let meta = pagination::metadata(&page);
    let mut data = Vec::with_capacity(page.items().len());
    for row in page.into_items() {
        if let Some(event) = activity::resource(&access, &readable, row).await? {
            data.push(event);
        }
    }
    Ok(Json(CursorPage { data, meta }))
}
