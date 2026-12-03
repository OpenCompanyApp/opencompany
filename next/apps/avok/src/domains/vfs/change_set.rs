//! A completed VFS mutation batch. Shell and future Code Mode adapters stage
//! through the mount contracts. Review and apply consume the same journal.

use std::collections::BTreeMap;

use laravel::{Result, str::Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    domains::{
        docs::{Documents, overlay::PreparedDocuments},
        events::{EventEnvelope, EventLog},
    },
    models::runtime::{self, RuntimeApproval},
};

use super::{Binding, audit, records::PreparedRecords};

/// Frozen draft and audit inputs. Construct this only after the invoking
/// program has finished successfully. A parked set is encrypted as a whole.
#[derive(Deserialize, Serialize)]
pub(super) struct ChangeSet {
    pub id: Uuid,
    pub workspace: Uuid,
    pub run: Uuid,
    pub docs: PreparedDocuments,
    pub records: PreparedRecords,
    #[serde(default)]
    pub files: super::files::PreparedFiles,
    pub tools: BTreeMap<String, String>,
    pub mutations: Vec<EventEnvelope>,
    #[serde(default)]
    pub direct_tool: Option<String>,
}

pub(super) enum Publication {
    NeedsApproval(Box<ChangeSet>),
    Applied(Value),
}

impl ChangeSet {
    /// Ordered receipt items contain operation identities and classes. Bytes,
    /// source text, and private filesystem aliases stay inside the journal.
    pub(super) fn items(&self) -> Vec<Value> {
        items(&self.mutations)
    }

    /// Shell and Code Mode own no wider storage transaction.
    pub(super) async fn publish(
        self,
        actor: &Binding<'_>,
        events: EventLog,
        outer_tool: &str,
        review_required: bool,
        approved: Option<RuntimeApproval>,
    ) -> Result<Publication> {
        self.publish_prepared(
            actor,
            events,
            outer_tool,
            review_required,
            approved,
            &mut Vec::new(),
        )
        .await
    }

    /// Recheck live authority and observed bases before committing. A caller
    /// with a wider transaction keeps storage cleanup handles until it commits.
    pub(super) async fn publish_prepared(
        mut self,
        actor: &Binding<'_>,
        events: EventLog,
        outer_tool: &str,
        review_required: bool,
        approved: Option<RuntimeApproval>,
        retained: &mut Vec<crate::domains::files::StagedObject>,
    ) -> Result<Publication> {
        if self.workspace != actor.scope().id() || self.run != actor.context.run.id {
            return Err(laravel::abort(404));
        }
        let mut objects = Vec::new();
        let result = actor
            .scope()
            .serialize(async || {
                if !actor.context.checkpoint().await? {
                    return Err(laravel::Error::msg("VFS run ownership was lost."));
                }
                let current = runtime::find_run(actor.scope(), self.run)
                    .await?
                    .ok_or_else(|| laravel::abort(404))?;
                if current.agent_id.as_deref() != Some(actor.agent)
                    || current.on_behalf_of_user_id.as_deref() != actor.represented()
                {
                    return Err(laravel::abort(403));
                }
                if let Some(row) = &approved
                    && (row.status != "approved"
                        || row.requester_id != actor.agent
                        || row.channel_id != current.channel_id
                        || !crate::domains::runtime::approvals::valid_human_decision(
                            actor.scope(),
                            row,
                        )
                        .await?)
                {
                    return Err(laravel::Error::new(
                        403,
                        vfs_shell::ShellError::new(
                            "permission_denied",
                            "The decision no longer has human approval authority.",
                            json!({}),
                        ),
                    ));
                }
                // This gate may have changed since the syntax preflight.
                // Hard denies and actual delete class still apply to the set.
                let outer_review = actor
                    .check_domain_tool(outer_tool, "/")
                    .await
                    .map_err(|error| laravel::Error::new(403, error))?;
                let set_review = actor
                    .check_domain_tool("vfs_write", "/")
                    .await
                    .map_err(|error| laravel::Error::new(403, error))?
                    || self.needs_delete_approval(actor).await?;
                let backing_review = actor.domain_tools_need_approval(&self.tools).await?;
                if approved.is_none()
                    && (review_required
                        || set_review
                        || backing_review
                        || (outer_review && !actor.context.grant_authorized()))
                {
                    if actor.context.human_approved() {
                        // A legacy approval which did not include this set cannot
                        // authorize a newly discovered backing requirement.
                        return Err(laravel::Error::new(
                            403,
                            vfs_shell::ShellError::new(
                                "permission_denied",
                                "The staged changes were not part of the approval.",
                                json!({}),
                            ),
                        ));
                    }
                    return Ok(Publication::NeedsApproval(Box::new(self)));
                }
                let approval_id = approved.as_ref().map(|row| row.id.as_str());
                let receipts = runtime::change_set_receipts(&self.items(), "applied", None);
                Box::pin(self.records.validate(actor)).await?;
                let docs = Documents::for_agent(actor.scope(), actor.agent, actor.represented())
                    .await?
                    .for_run(actor.context.run.id, actor.causality());
                Box::pin(self.docs.publish(&docs)).await?;
                Box::pin(self.records.publish(actor)).await?;
                Box::pin(self.files.publish(actor, &mut objects)).await?;
                let count = self.mutations.len();
                for mut event in self.mutations.drain(..) {
                    if let Some(payload) = event.payload.as_mut() {
                        payload["approval_id"] = json!(approval_id);
                        if approval_id.is_some() {
                            payload["surface"] = json!("approval_replay");
                        }
                    }
                    events.append_current(actor.scope(), event).await?;
                }
                let mut receipt = audit::change_set(actor, self.id, count)?;
                receipt.payload = Some(json!({
                    "change_set_id": self.id, "mutation_count": count,
                    "approval_id": approval_id, "receipts": receipts,
                }));
                events.append_current(actor.scope(), receipt).await?;
                if let Some(mut row) = approved {
                    runtime::complete_change_set(actor.scope(), &mut row, receipts.clone()).await?;
                }
                Ok(Publication::Applied(
                    json!({"id": self.id, "receipts": receipts}),
                ))
            })
            .await;
        match result {
            Ok(Publication::Applied(receipt)) => {
                retained.extend(objects);
                Ok(Publication::Applied(receipt))
            }
            Err(error) => {
                for object in objects {
                    object.discard().await;
                }
                Err(error)
            }
            pending => pending,
        }
    }

    async fn needs_delete_approval(&self, actor: &Binding<'_>) -> Result<bool> {
        use opencompany_authz::{Effect, policy};
        if self.mutations.iter().any(|event| {
            event
                .payload
                .as_ref()
                .is_some_and(|payload| payload["action_class"] == "delete")
        }) {
            let facts = actor
                .editor_facts("/")
                .await
                .map_err(|error| laravel::Error::new(403, error))?;
            Ok(
                policy::preset_gate(policy::ActionClass::Delete, facts.workspace.preset)
                    == Effect::ApprovalRequired,
            )
        } else {
            Ok(false)
        }
    }
}

pub(super) fn items(mutations: &[EventEnvelope]) -> Vec<Value> {
    mutations
        .iter()
        .enumerate()
        .map(|(index, event)| {
            let payload = event.payload.as_ref().unwrap_or(&Value::Null);
            json!({
                "index": index + 1,
                "operation": payload["operation"],
                "action_class": payload["action_class"],
                "object_type": payload["subject"]["backend_type"],
                "object_id": payload["subject"]["backend_id"],
            })
        })
        .collect()
}
