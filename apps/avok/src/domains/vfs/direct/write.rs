//! Single-operation VFS journals. The provider can park the exact staged
//! operation for human review and resume without resolving the path again.

use std::time::Instant;

use futures_util::FutureExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vfs_shell::{ExecutionMode, ShellError};

use crate::{
    domains::{
        files::StagedObject,
        runtime::tools::{ParkedTool, RegistryCall},
    },
    models::{
        runtime::{self, RuntimeApproval},
        vfs as store,
    },
};

use super::{
    Audit, Binding, CEILING, DirectTool, MountRegistry, Write, host, operation, shell_abort,
};
use crate::domains::vfs::{
    change_set::{ChangeSet, Publication},
    mounts::domain_error,
};

impl DirectTool {
    /// Parse and stage exactly one mount operation. A keyed retry, the set's
    /// publication and its VFS idempotency receipt share the workspace lock.
    pub(super) async fn writer(
        &self,
        actor: &Binding<'_>,
        mounts: &MountRegistry,
        audit: &mut Audit,
        args: &Value,
        call: &RegistryCall<'_>,
    ) -> laravel::Result<Value> {
        let start = Instant::now();
        let (path, operation) = operation(&self.definition.name, args).map_err(shell_abort)?;
        let class = actor.context.authorized_class().as_str();
        let mode = if args["dry_run"].as_bool() == Some(true) {
            ExecutionMode::DryRun
        } else {
            ExecutionMode::Apply
        };
        let request = WriteRequest {
            path: &path,
            operation: &operation,
            class,
            mode,
        };
        let key = Replay::new(actor, &self.definition.name, &path, args, mode)?;
        let mut objects = Vec::new();
        let result = if let Some(stage) = actor.context.staged_vfs {
            if key.is_some() {
                Err(shell_abort(ShellError::invalid(
                    "Code Mode uses the runtime callback slot for replay. Omit idempotency_key.",
                )))
            } else {
                stage
                    .write(
                        actor,
                        mounts,
                        &self.definition.name,
                        &path,
                        &operation,
                        mode,
                    )
                    .await
                    .map(WriteOutcome::Result)
            }
        } else if let Some(approval) = call.approved_change_set().await? {
            self.replay_approved(
                actor,
                mounts,
                request,
                call,
                key.as_ref(),
                approval,
                &mut objects,
            )
            .await
        } else if let Some(key) = &key {
            actor
                .scope()
                .serialize(async || {
                    if !actor.context.checkpoint().await? {
                        return Err(laravel::Error::msg("VFS run ownership was lost."));
                    }
                    if let Some(output) = key.prior(actor, mounts, &path).await? {
                        return Ok(WriteOutcome::Result(output));
                    }
                    let output =
                        Box::pin(self.write(actor, mounts, request, call, &mut objects)).await?;
                    key.remember(actor, request, &output).await?;
                    Ok(output)
                })
                .await
        } else {
            Box::pin(actor.scope().serialize(async || {
                self.write(actor, mounts, request, call, &mut objects)
                    .boxed()
                    .await
            }))
            .await
        };
        if result.is_err() {
            for object in objects {
                object.discard().await;
            }
        }
        if let Err(error) = &result
            && let Some(error) = error.downcast_ref::<ShellError>()
        {
            audit.failure(
                actor,
                operation.operation(),
                &path,
                start,
                Some(class),
                error,
            )?;
        }
        match result? {
            WriteOutcome::Result(output) => Ok(output),
            WriteOutcome::Parked(id) => Err(laravel::Error::new(422, ParkedTool::ChangeSet(id))),
        }
    }

    /// The agent working area uses its own protected document API. Governed
    /// workspace mounts use the frozen journal shared with shell writes.
    async fn write(
        &self,
        actor: &Binding<'_>,
        mounts: &MountRegistry,
        request: WriteRequest<'_>,
        call: &RegistryCall<'_>,
        objects: &mut Vec<StagedObject>,
    ) -> laravel::Result<WriteOutcome> {
        let WriteRequest {
            path,
            operation,
            mode,
            class,
        } = request;
        if !staged_path(path) {
            let applied = host::apply_write(
                actor,
                mounts,
                self.events,
                path,
                operation,
                mode,
                class,
                None,
                None,
            )
            .await?;
            return Ok(WriteOutcome::Result(applied.output));
        }
        let (applied, changes) =
            host::stage_single(actor, mounts, path, operation, class, mode).await?;
        let Some(mut changes) = changes else {
            return Ok(WriteOutcome::Result(applied.output));
        };
        changes.direct_tool = Some(self.definition.name.clone());
        self.publish(
            actor,
            mounts,
            path,
            call,
            FrozenWrite {
                changes,
                output: applied.output,
            },
            None,
            objects,
        )
        .await
    }

    /// The review pins the already-resolved object and base. Never stage
    /// again from the original path or from tool-supplied values after consent.
    #[allow(clippy::too_many_arguments)]
    async fn replay_approved(
        &self,
        actor: &Binding<'_>,
        mounts: &MountRegistry,
        request: WriteRequest<'_>,
        call: &RegistryCall<'_>,
        key: Option<&Replay<'_>>,
        approval: RuntimeApproval,
        objects: &mut Vec<StagedObject>,
    ) -> laravel::Result<WriteOutcome> {
        let review = approval
            .change_set()
            .ok_or_else(|| laravel::Error::msg("Missing VFS review."))?;
        let ciphertext = review["ciphertext"]
            .as_str()
            .ok_or_else(|| laravel::Error::msg("Missing approved VFS journal."))?;
        let frozen: FrozenWrite =
            serde_json::from_str(&self.encryption.decrypt_string(ciphertext)?)?;
        if review["id"].as_str() != Some(frozen.changes.id.to_string().as_str())
            || frozen.changes.direct_tool.as_deref() != Some(&self.definition.name)
        {
            return Err(laravel::Error::msg(
                "Approved VFS journal does not match the card.",
            ));
        }
        let approval_id = approval.id.clone();
        actor
            .scope()
            .serialize(async || {
                let output = self
                    .publish(
                        actor,
                        mounts,
                        request.path,
                        call,
                        frozen,
                        Some(approval),
                        objects,
                    )
                    .boxed()
                    .await?;
                if let Some(key) = key {
                    key.finish(actor, &approval_id, &output).await?;
                }
                Ok(output)
            })
            .await
    }

    /// One review, one mutation receipt. Convert an aborted approved set to
    /// a terminal receipt so the same card cannot retry a stale snapshot.
    #[allow(clippy::too_many_arguments)]
    async fn publish(
        &self,
        actor: &Binding<'_>,
        mounts: &MountRegistry,
        path: &str,
        call: &RegistryCall<'_>,
        frozen: FrozenWrite,
        approval: Option<RuntimeApproval>,
        objects: &mut Vec<StagedObject>,
    ) -> laravel::Result<WriteOutcome> {
        let FrozenWrite {
            changes,
            mut output,
        } = frozen;
        let id = changes.id;
        let items = changes.items();
        let approval_id = approval.as_ref().map(|row| row.id.clone());
        let publication = changes
            .publish_prepared(
                actor,
                self.events,
                &self.definition.name,
                call.review_required(),
                approval,
                objects,
            )
            .boxed();
        match publication.await {
            Ok(Publication::NeedsApproval(changes)) => {
                if !call.can_stage_approval() {
                    return Err(shell_abort(ShellError::new(
                        "approval_required",
                        "Run this mutation by itself to request approval.",
                        json!({"path":path}),
                    )));
                }
                let tools = changes.tools.keys().cloned().collect::<Vec<_>>();
                let frozen = FrozenWrite {
                    changes: *changes,
                    output,
                };
                let ciphertext = self
                    .encryption
                    .encrypt_string(&serde_json::to_string(&frozen)?)?;
                let approval = call
                    .park_change_set(json!({
                        "id": id, "items": items, "required_tools": tools, "ciphertext": ciphertext,
                    }))
                    .await?;
                Ok(WriteOutcome::Parked(approval))
            }
            Ok(Publication::Applied(receipt)) => {
                output["change_set"] = receipt;
                // Staged record versions are invocation-local. Expose live
                // versions for callers that immediately issue another edit.
                if let Some(path) = output["canonical_path"].as_str() {
                    let version = if path.starts_with("/files/") {
                        host::stat(actor, mounts, path)
                            .await
                            .map(|stat| stat.version)
                    } else {
                        host::read(actor, mounts, path, CEILING)
                            .await
                            .map(|body| body.version)
                    };
                    if let Ok(version) = version {
                        output["version"] = json!(version);
                    }
                }
                Ok(WriteOutcome::Result(output))
            }
            Err(error) => {
                let error = domain_error(path, error);
                let receipts = runtime::change_set_receipts(&items, "aborted", Some(error.code));
                if let Some(approval_id) = approval_id {
                    if !actor.context.checkpoint().await? {
                        return Err(laravel::Error::msg("VFS run ownership was lost."));
                    }
                    let mut row = runtime::find_approval(actor.scope(), &approval_id)
                        .await?
                        .ok_or_else(|| laravel::abort(404))?;
                    runtime::complete_change_set(actor.scope(), &mut row, receipts.clone()).await?;
                    return Ok(WriteOutcome::Result(json!({
                        "ok": false, "error": error, "change_set": {"id": id, "receipts": receipts},
                    })));
                }
                Err(shell_abort(error))
            }
        }
    }
}

/// Direct publication freezes only the journal and the prospective result.
#[derive(serde::Deserialize, serde::Serialize)]
struct FrozenWrite {
    changes: ChangeSet,
    output: Value,
}

#[derive(Clone, Copy)]
struct WriteRequest<'a> {
    path: &'a str,
    operation: &'a Write,
    class: &'a str,
    mode: ExecutionMode,
}

enum WriteOutcome {
    Result(Value),
    Parked(laravel::str::Uuid),
}

pub(super) fn staged_path(path: &str) -> bool {
    matches!(
        path.split('/').nth(1),
        Some("docs" | "tables" | "lists" | "tasks" | "files")
    )
}

fn pending(id: laravel::str::Uuid) -> Value {
    json!({"ok":true, "status":"pending_approval", "approval_id":id,
        "message":format!("Pending approval {id}.")})
}

/// The replay key binds the actor's represented principal and normalized
/// request. A pending retry joins the existing review and never stages again.
struct Replay<'a> {
    key: &'a str,
    signature: String,
}

impl<'a> Replay<'a> {
    fn new(
        actor: &Binding<'_>,
        name: &str,
        path: &str,
        args: &'a Value,
        mode: ExecutionMode,
    ) -> laravel::Result<Option<Self>> {
        let Some(key) = args["idempotency_key"]
            .as_str()
            .filter(|_| mode == ExecutionMode::Apply)
        else {
            return Ok(None);
        };
        if key.is_empty() || key.len() > 191 || key.contains('\0') {
            return Err(shell_abort(ShellError::invalid("Invalid idempotency key.")));
        }
        let mut normalized = json!([name, actor.represented(), path, args]);
        normalized.sort_all_objects();
        let signature = hex::encode(Sha256::digest(normalized.to_string()));
        Ok(Some(Self { key, signature }))
    }

    async fn prior(
        &self,
        actor: &Binding<'_>,
        mounts: &MountRegistry,
        path: &str,
    ) -> laravel::Result<Option<Value>> {
        let Some(receipt) = store::replay(actor.scope(), actor.agent, self.key).await? else {
            return Ok(None);
        };
        if receipt["signature"] != self.signature {
            return Err(shell_abort(ShellError::new(
                "conflict",
                "This key already belongs to a different mutation.",
                json!([]),
            )));
        }
        let mut output = receipt["output"].clone();
        if let Some(approval) = output["approval_id"].as_str() {
            if let Some(row) = runtime::find_approval(actor.scope(), approval).await?
                && row.status == "rejected"
            {
                output = json!({"ok": false, "error": ShellError::new("approval_denied",
                    "Approval denied.", json!({"approval_id":approval}))});
            }
            return Ok(Some(output));
        }
        if output["ok"] == false {
            return Ok(Some(output));
        }
        // Recheck target visibility before releasing metadata from another run.
        let saved = output["canonical_path"].as_str().unwrap_or(path);
        let trash = (output["status"] == "trashed")
            .then(|| {
                saved
                    .strip_prefix("/docs/by-id/")
                    .map(|id| format!("/docs/.trash/{id}"))
            })
            .flatten();
        host::stat(actor, mounts, trash.as_deref().unwrap_or(saved))
            .await
            .map_err(shell_abort)?;
        Ok(Some(output))
    }

    async fn remember(
        &self,
        actor: &Binding<'_>,
        request: WriteRequest<'_>,
        outcome: &WriteOutcome,
    ) -> laravel::Result<()> {
        let output = match outcome {
            WriteOutcome::Result(output) => output.clone(),
            WriteOutcome::Parked(id) => pending(*id),
        };
        store::remember(
            actor.scope(),
            actor.agent,
            self.key,
            request.operation.operation(),
            request.path,
            json!({"signature":self.signature, "output":output}),
        )
        .await
    }

    async fn finish(
        &self,
        actor: &Binding<'_>,
        approval: &str,
        outcome: &WriteOutcome,
    ) -> laravel::Result<()> {
        if let WriteOutcome::Result(output) = outcome {
            store::finish_replay(
                actor.scope(),
                actor.agent,
                self.key,
                &self.signature,
                approval,
                output.clone(),
            )
            .await?;
        }
        Ok(())
    }
}
