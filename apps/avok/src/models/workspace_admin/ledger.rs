//! Scoped reads of the existing PHP-compatible authorization chain.

use laravel::{
    Result,
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use opencompany_authz::ledger::{LedgerEntry, stored_entry_hash};
use serde_json::{Value, json};

use crate::models::{
    tables_lists_page::Page,
    workspace_scope::{Direct, ScopedModel, WorkspaceOwned, WorkspaceScope},
};

/// Audit rows are writable only through the existing ledger service.
#[model(table = "authorization_ledger_entries")]
pub struct AuditEntry {
    pub id: String,
    pub workspace_id: Uuid,
    pub sequence: i64,
    pub kind: String,
    pub action: String,
    pub effect: String,
    pub reason_code: String,
    pub reason: Option<String>,
    pub actor_type: String,
    pub actor_id: Option<String>,
    pub on_behalf_of_id: Option<String>,
    pub resource_type: Option<String>,
    pub resource_id: Option<String>,
    pub policy_version: String,
    pub policy_hash: String,
    pub correlation_id: Option<String>,
    pub run_id: Option<String>,
    pub details: Option<Value>,
    pub trace: Option<Value>,
    pub occurred_at: Timestamp,
    pub prev_hash: Option<String>,
    pub entry_hash: String,
}

impl ScopedModel for AuditEntry {
    type Owner = Direct;
}
impl WorkspaceOwned for AuditEntry {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

impl AuditEntry {
    /// PHP casts top-level details to an object for the API, while the
    /// verifier must hash the raw stored array or object.
    pub(crate) fn resource(mut self) -> Self {
        if let Some(Value::Array(entries)) = self.details {
            self.details = Some(Value::Object(
                entries
                    .into_iter()
                    .enumerate()
                    .map(|(index, value)| (index.to_string(), value))
                    .collect(),
            ));
        }
        self
    }
}

/// Validated optional filters on the stored audit facts.
#[derive(Default)]
pub(crate) struct Filters {
    pub kind: Option<String>,
    pub action: Option<String>,
    pub effect: Option<String>,
    pub actor_id: Option<String>,
    pub resource_type: Option<String>,
    pub resource_id: Option<String>,
    pub correlation_id: Option<String>,
    pub since: Option<Timestamp>,
    pub until: Option<Timestamp>,
}

/// Apply all filters before reverse-sequence pagination.
pub(crate) async fn list(
    scope: &WorkspaceScope,
    filters: Filters,
    limit: u32,
    cursor: Option<&str>,
) -> Result<Page<AuditEntry>> {
    let mut query = scope.query::<AuditEntry>();
    if let Some(action) = filters.action {
        query = query.filter(if let Some(namespace) = action.strip_suffix(".*") {
            AuditEntry::action.like_case_sensitive(format!("{}.%", super::escape_like(namespace)))
        } else {
            AuditEntry::action.eq(action)
        });
    }
    for (column, value) in [
        (AuditEntry::kind.expr(), filters.kind),
        (AuditEntry::effect.expr(), filters.effect),
        (AuditEntry::actor_id.expr(), filters.actor_id),
        (AuditEntry::resource_type.expr(), filters.resource_type),
        (AuditEntry::resource_id.expr(), filters.resource_id),
        (AuditEntry::correlation_id.expr(), filters.correlation_id),
    ] {
        if let Some(value) = value {
            query = query.filter(column.eq(value));
        }
    }
    if let Some(since) = filters.since {
        query = query.filter(AuditEntry::occurred_at.ge(since));
    }
    if let Some(until) = filters.until {
        query = query.filter(AuditEntry::occurred_at.le(until));
    }
    super::page(
        query,
        limit,
        cursor,
        AuditEntry::sequence.expr(),
        true,
        |row| (row.sequence, row.id.clone()),
    )
    .await
}

/// Validate the stored predecessor, sequence and canonical hash. Bound memory
/// by walking batches, and capture the head so new appends cannot extend the scan.
pub(crate) async fn verify(scope: &WorkspaceScope) -> Result<Value> {
    let head = scope
        .query::<AuditEntry>()
        .order_by(AuditEntry::sequence.desc())
        .first()
        .await?
        .map_or(0, |row| row.sequence);
    let mut checked = 0i64;
    let mut previous = None;
    let mut after = None;
    loop {
        let mut query = scope
            .query::<AuditEntry>()
            .filter(AuditEntry::sequence.le(head));
        if let Some(sequence) = after {
            query = query.filter(AuditEntry::sequence.gt(sequence));
        }
        let batch = query
            .order_by(AuditEntry::sequence.asc())
            .limit(256)
            .get()
            .await?;
        if batch.is_empty() {
            return Ok(json!({"ok": true, "checked": checked, "broken_at": null}));
        }
        for row in batch {
            let hash_matches = || -> Result<bool> {
                let entry: LedgerEntry = serde_json::from_value(serde_json::to_value(&row)?)?;
                Ok(stored_entry_hash(&entry, previous.as_deref())? == row.entry_hash)
            };
            if checked.checked_add(1) != Some(row.sequence)
                || row.prev_hash != previous
                || !hash_matches().unwrap_or(false)
            {
                return Ok(json!({"ok": false, "checked": checked, "broken_at": row.sequence}));
            }
            checked = row.sequence;
            previous = Some(row.entry_hash);
            after = Some(row.sequence);
        }
    }
}
