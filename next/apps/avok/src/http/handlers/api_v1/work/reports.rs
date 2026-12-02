//! Directory and Work counters for the SPA.

use axum::extract::{Query, rejection::QueryRejection};
use laravel::http::Json;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    domains::{
        chat::invalid,
        work::{WorkAccess, actor, reports},
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
        handlers::api_v1::chat::pagination,
    },
    models::workspaces::list_participants,
};

use super::{Page, parse_query};

/// List actors from workspace membership and workspace-owned agent rows.
pub(crate) async fn participants(
    workspace: AuthorizedWorkspace,
    input: Result<Query<Page>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let input = parse_query(input)?;
    let limit = input.limit()? as usize;
    let people = list_participants(workspace.scope()).await?;
    let (page, meta) =
        pagination::page_by_id(people, |person| &person.id, limit, input.cursor.as_deref())?;
    Ok(Json(CursorPage {
        data: page.iter().map(actor).collect(),
        meta,
    }))
}

/// Return the visible workspace work counters.
pub(crate) async fn status(
    workspace: AuthorizedWorkspace,
    principal: Principal,
) -> laravel::Result<Json<Value>> {
    Ok(Json(
        reports::status(&WorkAccess::new(&workspace, &principal)).await?,
    ))
}

#[derive(Deserialize)]
pub(crate) struct UsageQuery {
    period: Option<String>,
}

/// Return the runtime ledger totals in the requested rolling window.
pub(crate) async fn usage(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    input: Result<Query<UsageQuery>, QueryRejection>,
) -> laravel::Result<Json<Value>> {
    let query = parse_query(input)?;
    let days = match query.period.as_deref() {
        Some("7") => Some(7),
        None | Some("30") => Some(30),
        Some("90") => Some(90),
        Some("all") => None,
        _ => return Err(invalid("period", "Invalid usage period.")),
    };
    Ok(Json(
        reports::token_usage(&WorkAccess::new(&workspace, &principal), days).await?,
    ))
}
