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
    time::Timestamp,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::{
        chat::{invalid, not_found},
        work::{
            WorkAccess,
            approvals::{self, ExceptionScope, Responder},
        },
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
        handlers::api_v1::chat::pagination,
    },
    models::{
        work::{
            approvals::{self as repository, ApprovalCounts, ApprovalFilters},
            replay,
        },
        workspaces::participant,
    },
};

use super::{Page, body, key, nullable_text, one_of, parse_query, text, valid_text};

/// Types a caller may create. Purge approvals come only from the governed purge flow.
const TYPES: &[&str] = &["budget", "action", "spawn", "access"];
/// List filter types. `purge` and `expired` are valid filters from GIN-2863; they match
/// nothing until governed purge (GIN-2873) creates such approvals.
const FILTER_TYPES: &[&str] = &["budget", "action", "spawn", "access", "purge", "trash"];
const STATUSES: &[&str] = &[
    "pending",
    "partially_approved",
    "approved",
    "rejected",
    "expired",
];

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
    let input = parse_query(input)?;
    let limit = input.page.limit()?;
    let cursor = input.page.cursor.as_deref();
    pagination::validate_timestamp_cursor(cursor, "approval_requests", false)?;
    let access = WorkAccess::new(&workspace, &principal);
    let scope = access.scope();
    let readable = access.readable().await?;
    if input
        .search
        .as_deref()
        .is_some_and(|search| !valid_text(search, 255))
    {
        return Err(invalid("search", "Invalid search text."));
    }
    let hidden = crate::domains::work::trash::hidden(&workspace, principal.id()).await?;
    let filters = ApprovalFilters {
        hidden: &hidden,
        status: input
            .status
            .as_deref()
            .map(|status| one_of(status, "status", STATUSES))
            .transpose()?,
        kind: input
            .kind
            .as_deref()
            .map(|kind| one_of(kind, "type", FILTER_TYPES))
            .transpose()?,
        search: input.search.as_deref(),
    };
    let page = repository::page(scope, &readable, filters, limit, cursor).await?;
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
) -> laravel::Result<Json<ApprovalCounts>> {
    let access = WorkAccess::new(&workspace, &principal);
    let readable = access.readable().await?;
    Ok(Json(
        repository::counts(
            access.scope(),
            &readable,
            &crate::domains::work::trash::hidden(&workspace, principal.id()).await?,
        )
        .await?,
    ))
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
        || {
            Box::pin(async {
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
            })
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(value)))
}

/// Parse a time-limited exception's expiry as the shared `Timestamp` schema: an RFC 3339
/// instant in UTC with a `Z` suffix. A missing, non-string or offset value is the same
/// field error, because PHP (GIN-2877) and the shared conformance cases expect exactly
/// this message. Offsets are rejected rather than normalised so both backends agree.
/// Whether the instant lies in the future is checked later, under the workspace lock.
fn utc_expiry(value: Option<&Value>) -> laravel::Result<Timestamp> {
    let rejected = || invalid("expires_at", "Enter an RFC 3339 expiry.");
    let text = value.and_then(Value::as_str).ok_or_else(rejected)?;
    if text.len() > 64 || !text.ends_with('Z') {
        return Err(rejected());
    }
    text.parse::<Timestamp>().map_err(|_| rejected())
}

/// Decide the recorded call and optionally retain its exact authority.
pub(crate) async fn decide(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Path>,
    input: Result<RawJson<Value>, JsonRejection>,
) -> laravel::Result<Json<Value>> {
    let fields = body(input, &["decision", "scope", "expires_at"])?;
    let status = one_of(
        text(&fields, "decision", 255)?,
        "decision",
        &["approved", "rejected"],
    )?;
    let choice = fields
        .get("scope")
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| invalid("scope", "Choose a scope."))
        })
        .transpose()?;
    if status == "rejected" && choice.is_some() {
        return Err(invalid(
            "scope",
            "Only an approval can create an exception.",
        ));
    }
    if choice != Some("until") && fields.contains_key("expires_at") {
        return Err(invalid(
            "expires_at",
            "Only a time-limited exception has an expiry.",
        ));
    }
    let exception = match choice.unwrap_or("once") {
        "once" => ExceptionScope::Once,
        "run" => ExceptionScope::Run,
        "task" => ExceptionScope::Task,
        "until" => ExceptionScope::Until(utc_expiry(fields.get("expires_at"))?),
        "always" => ExceptionScope::Always,
        _ => return Err(invalid("scope", "Choose a scope.")),
    };
    let access = WorkAccess::new(&workspace, &principal);
    let resolution = approvals::resolve(
        &workspace,
        Responder::Principal(&principal),
        &path.approval,
        status,
        exception,
    )
    .await?;
    Ok(Json(
        approvals::resolution_resource(&access, resolution).await?,
    ))
}
