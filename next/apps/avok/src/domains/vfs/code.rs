//! Code Mode mount adapter. Callback preflight binds fresh authority to a
//! shared private view. Only the completed, bounded guest can freeze that view.

use std::{sync::Arc, time::Instant};

use laravel::{Result, crypt::Encrypter, str::Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use vfs_shell::ExecutionMode;

use crate::{
    domains::{
        events::{EventEnvelope, EventLog},
        runtime::tools::{ParkedTool, RegistryCall, ToolContext},
    },
    models::runtime::{self, RuntimeApproval},
};

use super::{
    Binding, Overlay,
    audit::Audit,
    change_set::{ChangeSet, Publication},
    host::{WriteInput, prepare_write},
    mounts::{MountRegistry, Write, domain_error, not_writable},
};

/// The in-memory batch belongs to one provider invocation, including guest
/// restarts. A callback can read earlier drafts but cannot publish them.
pub(crate) struct CodeStage {
    pub(super) overlay: Arc<Overlay>,
    pub(super) id: Uuid,
    mutations: Mutex<Vec<EventEnvelope>>,
    review: Mutex<bool>,
}

impl CodeStage {
    /// Start a private view using the same mount journals as the VFS shell.
    pub(crate) fn new(context: &ToolContext<'_>) -> Self {
        Self {
            overlay: Arc::new(Overlay::new(context.scope, true)),
            id: Uuid::new_v4(),
            mutations: Mutex::default(),
            review: Mutex::default(),
        }
    }

    /// Stage only mounts with publication and conflict detection support.
    /// The caller has already entered the exact direct operation through preflight.
    pub(super) async fn write(
        &self,
        actor: &Binding<'_>,
        mounts: &MountRegistry,
        name: &str,
        path: &str,
        operation: &Write,
        mode: ExecutionMode,
    ) -> Result<Value> {
        if !matches!(
            path.split('/').nth(1),
            Some("docs" | "tables" | "lists" | "tasks" | "files")
        ) || !actor.context.checkpoint().await?
        {
            return Err(laravel::Error::new(403, not_writable(path)));
        }
        let (applied, event) = Box::pin(prepare_write(
            actor,
            mounts,
            WriteInput {
                path,
                operation,
                mode,
                class: actor.context.authorized_class().as_str(),
                item_key: None,
                audit_key: None,
                change_set_id: Some(self.id),
            },
        ))
        .await?;
        if let Some(event) = event {
            self.buffer(actor, name, path, vec![event]).await;
        }
        Ok(applied.output)
    }

    /// Keep a successful shell or direct mutation in this private batch.
    pub(super) async fn buffer(
        &self,
        actor: &Binding<'_>,
        name: &str,
        path: &str,
        mut events: Vec<EventEnvelope>,
    ) {
        // Preserve the callback's explicit deny on publication and accumulate
        // deferred approval without handing consent to Ruby.
        actor
            .tools
            .lock()
            .await
            .insert(name.to_owned(), path.to_owned());
        *self.review.lock().await |= actor.context.review_required();
        for event in &mut events {
            if let Some(payload) = &mut event.payload {
                payload["change_set_id"] = json!(self.id);
            }
        }
        self.mutations.lock().await.extend(events);
    }

    /// Freeze only after a clean guest exit. An empty set has no publication.
    pub(crate) async fn finish(
        self,
        context: &ToolContext<'_>,
        events: EventLog,
        encryption: &Encrypter,
        call: &RegistryCall<'_>,
        output: Value,
    ) -> Result<Value> {
        let mutations = self.mutations.into_inner();
        if mutations.is_empty() {
            return Ok(output);
        }
        let mut actor =
            Binding::new(context, events, true).map_err(|error| laravel::Error::new(403, error))?;
        actor.overlay = self.overlay;
        let frozen = FrozenCode {
            changes: actor.finish_staging(self.id, mutations).await,
            output,
        };
        Box::pin(publish(
            &actor,
            encryption,
            call,
            frozen,
            self.review.into_inner(),
            None,
        ))
        .await
    }

    /// Resume the exact approved journal without starting Ruby or replaying reads.
    pub(crate) async fn resume(
        context: &ToolContext<'_>,
        events: EventLog,
        encryption: &Encrypter,
        call: &RegistryCall<'_>,
        approval: RuntimeApproval,
    ) -> Result<Value> {
        let card = approval.change_set().ok_or_else(|| laravel::abort(404))?;
        let ciphertext = card["ciphertext"]
            .as_str()
            .ok_or_else(|| laravel::abort(404))?;
        let frozen: FrozenCode = serde_json::from_str(&encryption.decrypt_string(ciphertext)?)?;
        if card["id"].as_str() != Some(frozen.changes.id.to_string().as_str()) {
            return Err(laravel::abort(403));
        }
        let actor =
            Binding::new(context, events, true).map_err(|error| laravel::Error::new(403, error))?;
        Box::pin(publish(
            &actor,
            encryption,
            call,
            frozen,
            false,
            Some(approval),
        ))
        .await
    }
}

#[derive(Deserialize, Serialize)]
struct FrozenCode {
    changes: ChangeSet,
    output: Value,
}

/// Share the VFS commit boundary and existing human approval card. A failed
/// validation of an approved batch settles the card with aborted receipts.
async fn publish(
    actor: &Binding<'_>,
    encryption: &Encrypter,
    call: &RegistryCall<'_>,
    frozen: FrozenCode,
    review: bool,
    approval: Option<RuntimeApproval>,
) -> Result<Value> {
    let FrozenCode {
        changes,
        mut output,
    } = frozen;
    let id = changes.id;
    let items = changes.items();
    let approval_id = approval.as_ref().map(|approval| approval.id.clone());
    match Box::pin(changes.publish(
        actor,
        actor.events,
        "code_exec",
        review || call.review_required(),
        approval,
    ))
    .await
    {
        Ok(Publication::NeedsApproval(changes)) => {
            let ciphertext = encryption.encrypt_string(&serde_json::to_string(&FrozenCode {
                changes: *changes,
                output,
            })?)?;
            let approval = call
                .park_change_set(json!({
                    "id": id, "items": items, "ciphertext": ciphertext,
                }))
                .await?;
            Err(laravel::Error::new(422, ParkedTool::ChangeSet(approval)))
        }
        Ok(Publication::Applied(receipt)) => {
            output["effect_status"] = json!("applied");
            output["change_set"] = receipt;
            Ok(output)
        }
        Err(error) => {
            let error = domain_error("/", error);
            let receipts = runtime::change_set_receipts(&items, "aborted", Some(error.code));
            let mut audit = Audit::default();
            audit.failure(actor, "commit", "/", Instant::now(), None, &error)?;
            audit.flush(actor.scope(), actor.events).await?;
            if let Some(approval) = approval_id {
                actor
                    .scope()
                    .serialize(async || {
                        if !actor.context.checkpoint().await? {
                            return Err(laravel::Error::msg("Code Mode run ownership was lost."));
                        }
                        let mut row = runtime::find_approval(actor.scope(), &approval)
                            .await?
                            .ok_or_else(|| laravel::abort(404))?;
                        runtime::complete_change_set(actor.scope(), &mut row, receipts.clone())
                            .await
                    })
                    .await?;
            }
            output["error"] = json!({"code": error.code, "message": error.message});
            output["result"] = Value::Null;
            output["effect_status"] = json!("aborted");
            output["change_set"] = json!({"id": id, "receipts": receipts});
            Ok(output)
        }
    }
}
