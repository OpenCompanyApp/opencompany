//! Runtime approval records use the existing Work approval table. A parked
//! step is bound to the exact run, surface, sequence and tool definition digest.

use laravel::{
    model::{Column, model},
    numeric::Decimal,
    pagination::{CursorPaginator, Paginate},
    str::Uuid,
    time::Timestamp,
};
use serde_json::{Value, json};

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

use super::{Lease, ToolPosition, executions::live_task};

/// Workspace-owned approval card projection. Rows with a legacy NULL tenant
/// are outside every scoped query.
#[model(table = "approval_requests")]
pub struct RuntimeApproval {
    pub required_approvals: i32,
    pub requires_admin_approval: bool,
    pub id: String,
    pub workspace_id: Uuid,
    #[column("type")]
    pub kind: String,
    pub title: String,
    pub description: String,
    pub status: String,
    pub amount: Option<Decimal>,
    pub requester_id: String,
    pub channel_id: Option<String>,
    pub responded_by_id: Option<String>,
    pub responded_at: Option<Timestamp>,
    pub expires_at: Option<Timestamp>,
    pub purge_completed_at: Option<Timestamp>,
    pub tool_execution_context: Option<Value>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl RuntimeApproval {
    /// A pending card stops being actionable at its expiry, even before a sweep.
    pub(crate) fn effective_status(&self) -> &str {
        if matches!(self.status.as_str(), "pending" | "partially_approved")
            && self
                .expires_at
                .is_some_and(|at| at.as_second() <= Timestamp::now().as_second())
        {
            "expired"
        } else {
            &self.status
        }
    }

    /// Open cards can receive another distinct human decision.
    pub(crate) fn is_open(&self) -> bool {
        matches!(self.effective_status(), "pending" | "partially_approved")
    }

    /// Link a Work resolution to the exact runtime continuation, when present.
    pub fn run_id(&self) -> Option<Uuid> {
        self.tool_execution_context
            .as_ref()?
            .get("runtime")?
            .get("run_id")?
            .as_str()?
            .parse()
            .ok()
    }

    /// Safe review metadata and encrypted publication state for a VFS set.
    pub(crate) fn change_set(&self) -> Option<&Value> {
        self.tool_execution_context.as_ref()?.get("vfs_change_set")
    }

    /// Legacy cards and native cards made before pinning can be approved once.
    pub(crate) fn pin(&self) -> Option<CallPin> {
        let pin: CallPin =
            serde_json::from_value(self.tool_execution_context.as_ref()?.get("pin")?.clone())
                .ok()?;
        (pin.digest.len() == 64
            && pin
                .digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            && !pin.tool.is_empty()
            && pin.tool.len() <= 64
            && pin
                .tool
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')))
        .then_some(pin)
    }
}

impl ScopedModel for RuntimeApproval {
    type Owner = Direct;
}

impl WorkspaceOwned for RuntimeApproval {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Safe metadata from the trusted registry. The fingerprint includes the
/// pinned definition, arguments and implicit target. Inputs never enter the grant.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct CallPin {
    pub(crate) tool: String,
    pub(crate) action_class: opencompany_authz::policy::ActionClass,
    pub(crate) digest: String,
}

/// Load a Work decision through the runtime's workspace boundary.
pub(crate) async fn find_approval(
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<RuntimeApproval>> {
    scope.find::<RuntimeApproval>(id.to_owned()).await
}

/// List pending Work approval cards in a chat channel already authorized for
/// the caller. The Work authorization rules determine resolve capability.
pub fn approval_cards(
    scope: &WorkspaceScope,
    channel: &str,
    per_page: u64,
) -> Paginate<CursorPaginator<RuntimeApproval>> {
    scope
        .query::<RuntimeApproval>()
        .filter(RuntimeApproval::channel_id.eq(channel))
        .filter(crate::models::work::approvals::open_status())
        // A cursor requires a concrete timestamp. Imported rows may have
        // NULL here, so filter them before using the qualified expression.
        .filter(RuntimeApproval::created_at.is_not_null())
        .order_by(RuntimeApproval::created_at.expr().desc())
        .order_by(RuntimeApproval::id.desc())
        .cursor_paginate(per_page)
}

/// Find the prior card for this fenced run position. The caller must
/// validate the pin before accepting a decision from it.
pub(crate) async fn approval_for_position(
    scope: &WorkspaceScope,
    run_id: Uuid,
    call: &ToolPosition<'_>,
) -> laravel::Result<Option<RuntimeApproval>> {
    scope
        .query::<RuntimeApproval>()
        .filter(
            RuntimeApproval::tool_execution_context
                .path("runtime->run_id")
                .eq(run_id.to_string()),
        )
        .filter(
            RuntimeApproval::tool_execution_context
                .path("runtime->surface")
                .eq(call.surface),
        )
        .filter(
            RuntimeApproval::tool_execution_context
                .path("runtime->sequence")
                .eq(call.sequence.to_string()),
        )
        .first()
        .await
}

/// Request or reload the exact approval for one call. This operation never
/// resolves an approval or stores cleartext tool arguments.
pub(crate) async fn request_approval(
    scope: &WorkspaceScope,
    lease: Lease,
    call: ToolPosition<'_>,
    pin: &CallPin,
    change_set: Option<Value>,
) -> laravel::Result<Option<RuntimeApproval>> {
    scope
        .serialize(async || {
            let now = Timestamp::now();
            let Some((run, _)) = live_task(scope, lease, now).await? else {
                return Ok(None);
            };
            let Some(agent) = run.agent_id.as_deref() else {
                return Ok(None);
            };
            let run_id = run.id.to_string();
            let sequence = call.sequence.to_string();
            let mut binding = json!({
                "runtime": {
                    "run_id": run_id,
                    "surface": call.surface,
                    "sequence": sequence,
                    "signature": call.signature,
                },
                "pin": pin,
            });
            if let Some(row) = approval_for_position(scope, run.id, &call).await? {
                // A reloaded definition or different input may not use a previous
                // human decision at the same logical step.
                if row
                    .tool_execution_context
                    .as_ref()
                    .and_then(|context| context.get("runtime"))
                    != binding.get("runtime")
                    || row.requester_id != agent
                    || row.channel_id != run.channel_id
                    || row
                        .tool_execution_context
                        .as_ref()
                        .and_then(|context| context.get("pin"))
                        .is_some_and(|existing| Some(existing) != binding.get("pin"))
                    || change_set
                        .as_ref()
                        .is_some_and(|set| row.change_set() != Some(set))
                {
                    return Ok(None);
                }
                return Ok(Some(row));
            }
            let (title, description) = if let Some(set) = change_set {
                let count = set["items"].as_array().map_or(0, Vec::len);
                binding["vfs_change_set"] = set;
                (
                    "Approve workspace change set".to_owned(),
                    format!("The agent staged {count} workspace changes for approval."),
                )
            } else {
                (
                    format!("Approve {}", call.name),
                    "The agent requested approval for this tool call.".to_owned(),
                )
            };
            let preset = crate::models::global_tables::scoped_workspace_policy(scope)
                .await?
                .preset;
            let requirement =
                opencompany_authz::policy::approval_requirement(pin.action_class, preset);
            let id = Uuid::new_v4();
            let row = WorkspaceScope::create::<RuntimeApproval>(
                scope,
                id.to_string(),
                (),
                ScopedChanges::default()
                    .set(RuntimeApproval::kind, "action")?
                    .set(
                        RuntimeApproval::required_approvals,
                        requirement.count.max(1),
                    )?
                    .set(
                        RuntimeApproval::requires_admin_approval,
                        requirement.requires_admin,
                    )?
                    .set(RuntimeApproval::title, title)?
                    .set(RuntimeApproval::description, description)?
                    .set(RuntimeApproval::requester_id, agent)?
                    .set(RuntimeApproval::channel_id, run.channel_id.clone())?
                    .set(RuntimeApproval::tool_execution_context, binding)?
                    .set(RuntimeApproval::created_at, now)?
                    .set(RuntimeApproval::updated_at, now)?,
            )
            .await?;
            super::events::approval_requested(scope, &run, id, call.name).await?;
            Ok(row)
        })
        .await
}

/// Persist a definitive receipt from the original invocation. The caller
/// holds the workspace transition lock and has revalidated the approval.
pub(crate) async fn complete_change_set(
    scope: &WorkspaceScope,
    row: &mut RuntimeApproval,
    receipts: Value,
) -> laravel::Result<()> {
    let mut context = row
        .tool_execution_context
        .take()
        .filter(|value| value["vfs_change_set"]["ciphertext"].is_string())
        .ok_or_else(|| laravel::Error::msg("Missing approved change set."))?;
    let set = context["vfs_change_set"]
        .as_object_mut()
        .ok_or_else(|| laravel::Error::msg("Invalid approved change set."))?;
    set.remove("ciphertext");
    set.insert("receipts".into(), receipts);
    if WorkspaceScope::update::<RuntimeApproval>(
        scope,
        row.id.clone(),
        ScopedChanges::default()
            .set(RuntimeApproval::tool_execution_context, &context)?
            .set(RuntimeApproval::updated_at, Timestamp::now())?,
    )
    .await?
        != 1
    {
        return Err(laravel::abort(404));
    }
    row.tool_execution_context = Some(context);
    Ok(())
}

/// Fill one final receipt for every item in the human's original review.
pub(crate) fn change_set_receipts(items: &[Value], status: &str, error: Option<&str>) -> Value {
    Value::Array(
        items
            .iter()
            .map(|item| {
                let mut receipt = item.as_object().cloned().unwrap_or_default();
                receipt.insert("status".into(), json!(status));
                receipt.insert("error_code".into(), json!(error));
                Value::Object(receipt)
            })
            .collect(),
    )
}
