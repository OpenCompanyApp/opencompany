//! Filtered workspace audit queries and hash-chain verification.

use laravel::{
    Result,
    http::{Json, Request},
    time::Timestamp,
};
use serde_json::Value;

use super::{authorize, cursor, invalid, paged};
use crate::{
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
    },
    models::workspace_admin::ledger::{self, AuditEntry, Filters},
};

/// Read a page of entries after all authorization and filter checks.
pub(crate) async fn ledger(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> Result<Json<CursorPage<AuditEntry>>> {
    authorize(&workspace, &principal, "audit.read").await?;
    let (page, filters) = cursor(&request)?;
    let text = |field: &str, max| -> Result<Option<String>> {
        filters
            .get(field)
            .and_then(Value::as_str)
            .map(|value| {
                if !(1..=max).contains(&value.chars().count()) {
                    return Err(invalid(field, "The filter length is invalid."));
                }
                Ok(value.to_owned())
            })
            .transpose()
    };
    let enumerated = |field, allowed: &[&str]| -> Result<Option<String>> {
        let value = text(field, 32)?;
        if value
            .as_deref()
            .is_some_and(|value| !allowed.contains(&value))
        {
            return Err(invalid(field, "The filter value is invalid."));
        }
        Ok(value)
    };
    let date = |field| -> Result<Option<Timestamp>> {
        text(field, 40)?
            .map(|value| {
                value
                    .parse::<Timestamp>()
                    .map_err(|_| invalid(field, "Enter an ISO 8601 timestamp."))
            })
            .transpose()
    };
    let mut page = ledger::list(
        workspace.scope(),
        Filters {
            kind: enumerated("kind", &["decision", "security_change"])?,
            action: text("action", 128)?,
            effect: enumerated("effect", &["allow", "deny", "approval_required"])?,
            actor_id: text("actor_id", 255)?,
            resource_type: text("resource_type", 64)?,
            resource_id: text("resource_id", 255)?,
            correlation_id: text("correlation_id", 128)?,
            since: date("since")?,
            until: date("until")?,
        },
        page.validated_limit()?,
        page.cursor.as_deref(),
    )
    .await?;
    let data = std::mem::take(&mut page.data)
        .into_iter()
        .map(AuditEntry::resource)
        .collect();
    Ok(paged(page, data))
}

/// Report corruption without modifying any audit record.
pub(crate) async fn verify(
    workspace: AuthorizedWorkspace,
    principal: Principal,
) -> Result<Json<Value>> {
    authorize(&workspace, &principal, "audit.read").await?;
    Ok(Json(ledger::verify(workspace.scope()).await?))
}
