//! Workspace VFS host. Mount adapters translate virtual names into domain calls,
//! and the facade is the single audited boundary used by the shell and tools.

mod access;
mod agents;
mod approvals;
mod audit;
mod catalog;
mod change_set;
mod changes;
mod channels;
mod code;
mod data_commands;
mod direct;
mod docs;
mod file_worker;
pub mod file_worker_protocol;
mod files;
mod host;
mod lists;
mod mounts;
mod php_tools;
mod records;
mod routines;
mod tables;
mod tasks;
mod tools;
mod workspace;

pub(crate) use access::{agent_access, tool_areas};
pub(crate) use code::CodeStage;
pub use tools::register_tools;

use crate::{domains::runtime::tools::ToolContext, models::workspace_scope::WorkspaceScope};
use std::{collections::BTreeMap, sync::Arc};

use vfs_shell::ShellError;

/// Borrow the persisted runtime identity for the lifetime of an invocation.
/// The binding contains no IDs derived from model-supplied arguments.
pub(super) struct Binding<'a> {
    context: &'a ToolContext<'a>,
    agent: &'a str,
    events: crate::domains::events::EventLog,
    overlay: Arc<Overlay>,
}

/// Private mount state can be rebound to each independently authorized callback.
pub(super) struct Overlay {
    file_drafts: tokio::sync::Mutex<files::Drafts>,
    record_drafts: Option<tokio::sync::Mutex<records::Journal>>,
    drafts: tokio::sync::Mutex<crate::domains::docs::overlay::Drafts>,
    tools: tokio::sync::Mutex<BTreeMap<String, String>>,
}

impl std::ops::Deref for Binding<'_> {
    type Target = Overlay;

    fn deref(&self) -> &Overlay {
        &self.overlay
    }
}

impl<'a> Binding<'a> {
    fn new(
        context: &'a ToolContext<'a>,
        events: crate::domains::events::EventLog,
        tracking: bool,
    ) -> Result<Self, ShellError> {
        let agent = context
            .run
            .agent_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| ShellError::invalid("VFS requires an active agent."))?;
        let binding = Self {
            context,
            agent,
            events,
            overlay: context.staged_vfs.map_or_else(
                || Arc::new(Overlay::new(context.scope, tracking)),
                |stage| Arc::clone(&stage.overlay),
            ),
        };
        binding.check()?;
        Ok(binding)
    }

    fn check(&self) -> Result<(), ShellError> {
        if self.context.run.workspace_id != self.scope().id()
            || self.context.on_behalf_of != self.context.run.on_behalf_of_user_id.as_deref()
            || self.context.run.agent_id.as_deref() != Some(self.agent)
        {
            return Err(ShellError::invalid(
                "VFS workspace binding does not match the run.",
            ));
        }
        Ok(())
    }

    /// Keep a stored underlying document-tool deny or approval requirement
    /// effective through shell aliases and direct VFS tools.
    async fn require_domain_tool(&self, tool: &str, path: &str) -> Result<(), ShellError> {
        if self.check_domain_tool(tool, path).await? && self.record_drafts.is_none() {
            return Err(domain_approval_required(tool, path));
        }
        self.tools
            .lock()
            .await
            .entry(tool.to_owned())
            .or_insert_with(|| path.to_owned());
        Ok(())
    }

    /// Check all domain grants again under the same lock as publication.
    async fn domain_tools_need_approval(
        &self,
        tools: &BTreeMap<String, String>,
    ) -> laravel::Result<bool> {
        let mut approval_required = false;
        for (tool, path) in tools {
            approval_required |= self
                .check_domain_tool(tool, path)
                .await
                .map_err(|error| laravel::Error::new(403, error))?;
        }
        Ok(approval_required)
    }

    async fn check_domain_tool(&self, tool: &str, path: &str) -> Result<bool, ShellError> {
        use opencompany_authz::facts::Permission;
        let rule = crate::models::runtime::tool_permission(self.scope(), self.agent, tool)
            .await
            .map_err(|error| mounts::domain_error(path, error))?;
        if rule.is_some_and(|rule| matches!(rule.permission, Permission::Deny)) {
            return Err(ShellError::new(
                "permission_denied",
                "The underlying domain operation requires a separate grant.",
                serde_json::json!({"path": path, "tool": tool}),
            ));
        }
        Ok(rule.is_some_and(|rule| rule.requires_approval))
    }

    fn causality(&self) -> crate::domains::events::Causality {
        let run = self.context.run;
        crate::domains::events::Causality::from_event(
            run.causality_id.unwrap_or(run.id),
            u32::try_from(run.causality_depth).unwrap_or_default(),
            None,
        )
    }

    async fn editor_facts(&self, path: &str) -> Result<opencompany_authz::Facts, ShellError> {
        crate::http::auth::runtime_facts(self.scope(), self.agent, self.represented())
            .await
            .map_err(|error| mounts::domain_error(path, error))
    }

    fn editor<'b>(
        &'b self,
        facts: &'b opencompany_authz::Facts,
    ) -> crate::domains::tables_lists::Editor<'b> {
        use crate::domains::tables_lists::{AgentRunEdit, Editor};
        let edit = AgentRunEdit {
            run_id: self.context.run.id,
            on_behalf_of: self.represented(),
            causality: self.causality(),
            tool_policy: opencompany_authz::facts::ToolContext {
                trigger_started: matches!(
                    self.context.run.kind.as_str(),
                    "routine_agent" | "routine_script"
                ),
                ..Default::default()
            },
        };
        Editor::agent(*self.scope(), self.agent, facts, edit, &self.events)
            .with_runtime_decision(self.context)
    }

    /// The mount validates a private snapshot with a staging-only editor.
    fn mount_editor<'b>(
        &'b self,
        facts: &'b opencompany_authz::Facts,
    ) -> crate::domains::tables_lists::Editor<'b> {
        let editor = self.editor(facts);
        if self.record_drafts.is_some() {
            editor.for_vfs_staging()
        } else {
            editor
        }
    }

    fn scope(&self) -> &WorkspaceScope {
        self.context.scope
    }

    fn represented(&self) -> Option<&str> {
        self.context.on_behalf_of
    }

    /// Freeze the shared mount journals after a program exits. Shell and
    /// Code Mode adapters use the same actor for all of their mount calls.
    /// Preview callers discard the actor instead of completing a change set.
    async fn finish_staging(
        &self,
        id: laravel::str::Uuid,
        mutations: Vec<crate::domains::events::EventEnvelope>,
    ) -> change_set::ChangeSet {
        let drafts = std::mem::take(&mut *self.drafts.lock().await);
        let records = match &self.record_drafts {
            Some(records) => std::mem::take(&mut *records.lock().await),
            None => Default::default(),
        };
        change_set::ChangeSet {
            id,
            workspace: self.scope().id(),
            run: self.context.run.id,
            docs: drafts.prepare(),
            records: records.prepare(),
            files: std::mem::take(&mut *self.file_drafts.lock().await).prepare(),
            tools: std::mem::take(&mut *self.tools.lock().await),
            mutations,
            direct_tool: None,
        }
    }
}

impl Overlay {
    fn new(scope: &WorkspaceScope, tracking: bool) -> Self {
        Self {
            file_drafts: Default::default(),
            record_drafts: tracking.then(Default::default),
            drafts: tokio::sync::Mutex::new(crate::domains::docs::overlay::Drafts::new(
                scope, tracking,
            )),
            tools: Default::default(),
        }
    }
}

fn domain_approval_required(tool: &str, path: &str) -> ShellError {
    ShellError::new(
        "permission_denied",
        "The underlying domain operation requires a separate grant.",
        serde_json::json!({"path": path, "tool": tool}),
    )
}
