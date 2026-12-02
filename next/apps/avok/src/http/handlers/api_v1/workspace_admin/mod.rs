//! Workspace administration HTTP adapters and shared wire validation.

mod grants;
mod ledger;
mod membership;
mod settings;

pub(crate) use grants::{grant, grants, issue_grant, revoke_grant};
pub(crate) use ledger::{ledger, verify};
pub(crate) use membership::{
    invitations, issue_invitation, member, members, profile, remove_member, revoke_invitation,
    update_member, update_profile,
};
pub(crate) use settings::{command, diagnostics, disk_configuration, settings, update_settings};

use laravel::{
    Result,
    http::{Json, Request},
    routing::Params,
    str::Uuid,
};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::{
    domains::workspace_admin as admin,
    http::{
        api_v1::{CursorMeta, CursorPage, CursorQuery},
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{tables_lists_page::Page, workspace_admin::invalid},
};

type Path = Params<std::collections::BTreeMap<String, String>>;

/// Parse opaque route IDs without exposing malformed or missing targets.
fn uuid(path: &Path, key: &str) -> Result<Uuid> {
    path.0
        .get(key)
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| laravel::abort(404))
}

/// Preserve the common envelope and bound cursor input before repository access.
fn cursor(request: &Request) -> Result<(CursorQuery, Map<String, Value>)> {
    let mut options = CursorQuery {
        limit: None,
        cursor: None,
    };
    let mut filters = Map::new();
    for (name, value) in
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
    {
        match name.as_ref() {
            "cursor" => options.cursor = Some(value.into_owned()),
            "limit" => {
                options.limit = Some(
                    value
                        .parse()
                        .map_err(|_| invalid("limit", "Enter an integer from 1 to 100."))?,
                )
            }
            _ => {
                filters.insert(name.into_owned(), Value::String(value.into_owned()));
            }
        }
    }
    Ok((options, filters))
}

/// Adapt repository cursors without changing their order or encoding.
fn paged<T: Serialize, M>(page: Page<M>, data: Vec<T>) -> Json<CursorPage<T>> {
    Json(CursorPage {
        data,
        meta: CursorMeta {
            has_more: page.next.is_some(),
            next_cursor: page.next,
            prev_cursor: page.previous,
        },
    })
}

/// Check an action on the workspace itself.
async fn authorize(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    action: &str,
) -> Result<()> {
    admin::authorize(workspace, principal, action, workspace.facts()).await
}

/// Validate a JSON object with Rust's versioned error envelope.
fn object(request: &Request) -> Result<Map<String, Value>> {
    let body: Value = request.json()?;
    match body {
        Value::Object(body) => Ok(body),
        _ => Err(invalid("body", "A JSON object is required.")),
    }
}
