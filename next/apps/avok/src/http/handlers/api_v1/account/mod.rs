//! HTTP adapters for personal inbox and palette operations in the workspace.

pub(crate) mod credentials;

use std::collections::BTreeMap;

use laravel::{
    http::{Json, Request, StatusCode},
    routing::Params,
    time::civil::DateTime,
    validation::InvalidInput,
};
use serde::Deserialize;

use crate::{
    domains::account::{
        InboxItem, project,
        search::{SearchHit, SearchKind, workspace_search},
        valid_id,
    },
    http::{
        api_v1::{CursorMeta, CursorPage, CursorQuery},
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{
        account,
        tables_lists_page::{Page, PageRequest},
    },
};

/// Query input for the inbox and workspace palette.
struct Query {
    fields: BTreeMap<String, String>,
    limit: u32,
    cursor: Option<String>,
}

impl Query {
    fn from_request(request: &Request) -> laravel::Result<Self> {
        let mut fields: BTreeMap<_, _> =
            url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
                .into_owned()
                .collect();
        let query = CursorQuery {
            limit: fields
                .remove("limit")
                .map(|limit| limit.parse())
                .transpose()
                .map_err(|_| {
                    InvalidInput::new().with("limit", "Enter an integer from 1 to 100.")
                })?,
            cursor: fields.remove("cursor"),
        };
        Ok(Self {
            limit: query.validated_limit()?,
            cursor: query.cursor,
            fields,
        })
    }

    fn get(&self, field: &str) -> Option<&str> {
        self.fields.get(field).map(String::as_str)
    }
}

fn meta(next_cursor: Option<String>, prev_cursor: Option<String>) -> CursorMeta {
    CursorMeta {
        has_more: next_cursor.is_some(),
        next_cursor,
        prev_cursor,
    }
}

/// List the caller's notifications, newest first, optionally unread only.
pub(crate) async fn inbox(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<CursorPage<InboxItem>>> {
    let query = Query::from_request(&request)?;
    let unread_only = match query.get("unread_only") {
        None | Some("false") => false,
        Some("true") => true,
        _ => {
            return Err(InvalidInput::new()
                .with("unread_only", "Enter true or false.")
                .into());
        }
    };
    let page = PageRequest::<DateTime, String>::parse(query.limit, query.cursor.as_deref())?
        .validate_keys(|key, id| key.is_some_and(|time| time.year() > 0) && valid_id(id))?;
    let scope = workspace.scope();
    let Page {
        data,
        next,
        previous,
    } = account::inbox_page(scope, principal.id(), unread_only, page).await?;
    Ok(Json(CursorPage {
        data: project(scope, data).await?,
        meta: meta(next, previous),
    }))
}

/// Count the caller's unread items under the same visible workspace boundary.
pub(crate) async fn unread(
    workspace: AuthorizedWorkspace,
    principal: Principal,
) -> laravel::Result<Json<serde_json::Value>> {
    let count = account::unread(workspace.scope(), principal.id()).await?;
    Ok(Json(serde_json::json!({ "count": count })))
}

#[derive(Deserialize)]
pub(crate) struct NotificationPath {
    notification: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadState {
    is_read: bool,
}

/// Set the caller's read flag after the workspace write guard authorizes it.
pub(crate) async fn set_read(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<NotificationPath>,
    request: Request,
) -> laravel::Result<Json<InboxItem>> {
    let state: ReadState = serde_json::from_value(request.json()?)
        .map_err(|_| InvalidInput::new().with("is_read", "Supply the read state as a boolean."))?;
    if !valid_id(&path.notification) {
        return Err(laravel::abort(404));
    }
    let scope = workspace.scope();
    let row = account::set_read(scope, principal.id(), &path.notification, state.is_read).await?;
    let item = project(scope, vec![row])
        .await?
        .pop()
        .ok_or_else(|| laravel::Error::msg("Notification projection returned no row."))?;
    Ok(Json(item))
}

/// Mark all notifications currently visible to this workspace recipient.
pub(crate) async fn mark_all(
    workspace: AuthorizedWorkspace,
    principal: Principal,
) -> laravel::Result<StatusCode> {
    account::mark_all(workspace.scope(), principal.id()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Validate palette fields together, then search within the requested tenant.
pub(crate) async fn search(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<CursorPage<SearchHit>>> {
    let query = Query::from_request(&request)?;
    let mut invalid = InvalidInput::new();
    let term = query.get("q").unwrap_or_default().trim();
    if !valid_id(term) {
        invalid.add("q", "Enter a search term of 1 to 255 characters.");
    }
    let kind = match query.get("type") {
        Some("users") => SearchKind::Users,
        Some("channels") => SearchKind::Channels,
        Some("messages") => SearchKind::Messages,
        Some("tasks") => SearchKind::Tasks,
        Some("documents") => SearchKind::Documents,
        _ => {
            invalid.add("type", "Choose a workspace resource type.");
            SearchKind::Users
        }
    };
    let user_type = query.get("user_type");
    if user_type.is_some_and(|value| {
        query.get("type") != Some("users") || !matches!(value, "human" | "agent")
    }) {
        invalid.add("user_type", "Choose human or agent with type=users.");
    }
    if !invalid.is_empty() {
        return Err(invalid.into());
    }
    let Page {
        data,
        next,
        previous,
    } = workspace_search(
        &workspace,
        &principal,
        term,
        kind,
        user_type,
        query.limit,
        query.cursor.as_deref(),
    )
    .await?;
    Ok(Json(CursorPage {
        data,
        meta: meta(next, previous),
    }))
}
