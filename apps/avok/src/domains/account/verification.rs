//! Let the server's operator confirm an address that no mail can reach.

use opencompany_authz::{
    Effect,
    ledger::{EntryKind, LedgerEntry},
};
use serde_json::Value;

use crate::{
    http::auth::AuthorizationLedger,
    models::{account, global_tables, workspace_scope::WorkspaceScope},
};

/// What the operator needs to hear back.
pub(crate) enum Outcome {
    Verified,
    AlreadyVerified,
    UnknownAccount,
}

/// Mark the account with this address as verified, without a signed link. Only
/// a console command may call this: shell access to the server is the proof of
/// authority. Every workspace the account belongs to records the change in the
/// same transaction, with the operator as an unnamed system actor.
pub(crate) async fn verify_as_operator(email: &str) -> laravel::Result<Outcome> {
    account::transaction(async || {
        let Some(account) = global_tables::account_by_email(email).await? else {
            return Ok(Outcome::UnknownAccount);
        };
        if account.verified.is_some() {
            return Ok(Outcome::AlreadyVerified);
        }
        let address = account.email.as_deref().unwrap_or(email);
        if !global_tables::verify_account(&account.id, address).await? {
            return Ok(Outcome::UnknownAccount);
        }
        for membership in global_tables::memberships(&account.id).await? {
            let workspace = membership.workspace.id;
            AuthorizationLedger::record(
                &WorkspaceScope::new(workspace.parse()?),
                LedgerEntry {
                    workspace_id: workspace,
                    sequence: 0,
                    kind: EntryKind::SecurityChange,
                    action: "account.verify_email".into(),
                    effect: Effect::Allow,
                    reason_code: "server_operator".into(),
                    reason: Some("The server's operator verified this account.".into()),
                    actor_type: "system".into(),
                    actor_id: None,
                    on_behalf_of_id: None,
                    resource_type: Some("account".into()),
                    resource_id: Some(account.id.clone()),
                    policy_version: opencompany_authz::VERSION.into(),
                    policy_hash: opencompany_authz::policy_hash()?,
                    correlation_id: None,
                    run_id: None,
                    details: Value::Null,
                    trace: None,
                    occurred_at: laravel::now().timestamp().to_string(),
                },
            )
            .await?;
        }
        Ok(Outcome::Verified)
    })
    .await
}
