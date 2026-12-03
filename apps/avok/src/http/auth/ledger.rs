//! Public service for appending decision and security records to the audit chain.

use opencompany_authz::{Decision, ledger::LedgerEntry};
use serde_json::Value;

use super::Principal;
use crate::models::{global_tables, workspace_scope::WorkspaceScope};

/// The application owns serialization and storage. The pure authz crate
/// owns the historical hash format and detail redaction.
pub struct AuthorizationLedger;

impl AuthorizationLedger {
    /// Append to just this workspace's chain. Storage assigns and hashes the
    /// sequence inside the same transaction that locks the workspace root.
    pub async fn record(scope: &WorkspaceScope, entry: LedgerEntry) -> laravel::Result<String> {
        global_tables::append_authorization_entry(scope, entry).await
    }

    /// Audit a workspace gate when the policy's configured audit mode asks for it.
    pub(super) async fn workspace_decision(
        scope: &WorkspaceScope,
        principal: &Principal,
        action: &str,
        decision: &Decision,
    ) -> laravel::Result<()> {
        use opencompany_authz::ledger::EntryKind;
        if !opencompany_authz::audit_mode(action).records(decision.effect) {
            return Ok(());
        }
        let entry = LedgerEntry {
            workspace_id: scope.id().to_string(),
            sequence: 0,
            kind: EntryKind::Decision,
            action: action.to_owned(),
            effect: decision.effect,
            reason_code: decision.reason_code.into(),
            reason: Some(decision.reason.clone()),
            actor_type: principal.identity().kind().as_str().into(),
            actor_id: Some(principal.id().into()),
            on_behalf_of_id: None,
            resource_type: Some("workspace".into()),
            resource_id: Some(scope.id().to_string()),
            policy_version: decision.policy_version.into(),
            policy_hash: opencompany_authz::policy_hash()?,
            correlation_id: None,
            run_id: None,
            details: Value::Null,
            trace: Some(decision.trace.clone()),
            occurred_at: laravel::now().timestamp().to_string(),
        };
        Self::record(scope, entry).await?;
        Ok(())
    }
}
