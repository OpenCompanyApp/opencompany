//! Approval collections, annotated previews, and human decisions.

use axum::{
    Json as RawJson,
    extract::{
        Query,
        rejection::{JsonRejection, QueryRejection},
    },
};
use laravel::{
    http::{HeaderMap, Json, StatusCode},
    routing::Params,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::{
        chat::{invalid, not_found},
        work::{WorkAccess, approvals},
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
        handlers::api_v1::chat::pagination,
    },
    models::{
        runtime::RuntimeApproval,
        work::{approvals as repository, replay},
        workspaces::participant,
    },
};

use super::{Page, body, key, nullable_text, one_of, query, text, valid_text};

const TYPES: &[&str] = &["budget", "action", "spawn", "access"];
const STATUSES: &[&str] = &["pending", "approved", "rejected"];

#[derive(Deserialize)]
pub(crate) struct List {
    #[serde(flatten)]
    page: Page,
    status: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    search: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Path {
    approval: String,
}

/// List visible requests by creation time and stable row ID.
pub(crate) async fn index(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    input: Result<Query<List>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let input = query(input)?;
    let limit = input.page.limit()?;
    let cursor = input.page.cursor.as_deref();
    pagination::validate_timestamp_cursor(cursor, "approval_requests", false)?;
    let access = WorkAccess::new(&workspace, &principal);
    let scope = access.scope();
    let readable = access.readable().await?;
    let mut list = repository::visible_approvals(scope, &readable);
    if let Some(status) = &input.status {
        list = list.filter(RuntimeApproval::status.eq(one_of(status, "status", STATUSES)?));
    }
    if let Some(kind) = &input.kind {
        list = list.filter(RuntimeApproval::kind.eq(one_of(kind, "type", TYPES)?));
    }
    if let Some(search) = input.search {
        if !valid_text(&search, 255) {
            return Err(invalid("search", "Invalid search text."));
        }
        list = repository::search(scope, list, &search).await?;
    }
    let page = list
        .filter(RuntimeApproval::created_at.is_not_null())
        .order_by(RuntimeApproval::created_at.expr().desc())
        .order_by(RuntimeApproval::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await?;
    let meta = pagination::metadata(&page);
    let mut data = Vec::with_capacity(page.items().len());
    for row in page.into_items() {
        data.push(approvals::resource(&access, row).await?);
    }
    Ok(Json(CursorPage { data, meta }))
}

/// Return status totals using the same visibility predicate as the collection.
pub(crate) async fn counts(
    workspace: AuthorizedWorkspace,
    principal: Principal,
) -> laravel::Result<Json<Value>> {
    let access = WorkAccess::new(&workspace, &principal);
    let readable = access.readable().await?;
    let visible = || repository::visible_approvals(access.scope(), &readable);
    Ok(Json(json!({
        "total": visible().count().await?,
        "pending": visible().filter(RuntimeApproval::status.eq("pending")).count().await?,
        "approved": visible().filter(RuntimeApproval::status.eq("approved")).count().await?,
        "rejected": visible().filter(RuntimeApproval::status.eq("rejected")).count().await?,
    })))
}

/// Read one approval and its redacted scope preview.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Path>,
) -> laravel::Result<Json<Value>> {
    let access = WorkAccess::new(&workspace, &principal);
    let row = approvals::visible(&access, &path.approval).await?;
    Ok(Json(approvals::resource(&access, row).await?))
}

/// Validate references on every retry before returning a stored receipt.
pub(crate) async fn store_approval(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    headers: HeaderMap,
    input: Result<RawJson<Value>, JsonRejection>,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let fields = body(
        input,
        &[
            "type",
            "title",
            "description",
            "requester_id",
            "channel_id",
            "amount",
        ],
    )?;
    let kind = one_of(text(&fields, "type", 255)?, "type", TYPES)?;
    let title = text(&fields, "title", 255)?;
    let description = nullable_text(&fields, "description", usize::MAX)?.unwrap_or_default();
    let requester = text(&fields, "requester_id", 255)?;
    let channel = text(&fields, "channel_id", 255)?;
    let amount = match fields.get("amount") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let number = value
                .as_f64()
                .filter(|v| v.abs() <= 99_999_999.99)
                .ok_or_else(|| invalid("amount", "Invalid amount."))?;
            Some(
                format!("{number:.2}")
                    .parse()
                    .map_err(|_| invalid("amount", "Invalid amount."))?,
            )
        }
    };
    let access = WorkAccess::new(&workspace, &principal);
    let scope = access.scope();
    if !participant(scope, requester)
        .await?
        .is_some_and(|p| p.kind == "agent")
    {
        return Err(not_found());
    }
    access.require_visible(Some(channel)).await?;
    let value = replay(
        scope,
        principal.id(),
        "POST /approvals",
        key(&headers)?,
        &json!(&fields),
        201,
        async {
            let row = repository::insert_approval(
                scope,
                kind,
                title,
                description,
                requester,
                channel,
                amount,
            )
            .await?;
            approvals::emit(&access, &row, "created").await?;
            approvals::resource(&access, row).await
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(value)))
}

/// Record only the answer to the scope already attached to this request.
pub(crate) async fn decide(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Path>,
    input: Result<RawJson<Value>, JsonRejection>,
) -> laravel::Result<Json<Value>> {
    let fields = body(input, &["decision"])?;
    let status = one_of(
        text(&fields, "decision", 255)?,
        "decision",
        &["approved", "rejected"],
    )?;
    let access = WorkAccess::new(&workspace, &principal);
    let row = approvals::resolve(&access, &path.approval, status).await?;
    Ok(Json(approvals::resource(&access, row).await?))
}
