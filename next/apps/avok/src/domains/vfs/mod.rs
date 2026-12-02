//! Workspace VFS host. Mount adapters translate virtual names into domain calls,
//! and the facade is the single audited boundary used by the shell and tools.

mod agents;
mod audit;
mod catalog;
mod change_set;
mod changes;
mod channels;
mod direct;
mod docs;
mod host;
mod lists;
mod mounts;
mod records;
mod tables;
mod tools;
mod workspace;

pub use tools::register_tools;

use crate::{domains::runtime::tools::ToolContext, models::workspace_scope::WorkspaceScope};
use std::collections::BTreeMap;

use vfs_shell::ShellError;

/// Borrow the persisted runtime identity for the lifetime of an invocation.
/// The binding contains no IDs derived from model-supplied arguments.
pub(super) struct Binding<'a> {
    context: &'a ToolContext<'a>,
    agent: &'a str,
    events: crate::domains::events::EventLog,
    record_drafts: Option<tokio::sync::Mutex<records::Journal>>,
    drafts: tokio::sync::Mutex<crate::domains::docs::overlay::Drafts>,
    tools: tokio::sync::Mutex<BTreeMap<String, String>>,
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
            record_drafts: tracking.then(Default::default),
            drafts: tokio::sync::Mutex::new(crate::domains::docs::overlay::Drafts::new(
                context.scope,
                tracking,
            )),
            tools: Default::default(),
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
        self.check_domain_tool(tool, path).await?;
        self.tools
            .lock()
            .await
            .entry(tool.to_owned())
            .or_insert_with(|| path.to_owned());
        Ok(())
    }

    /// Check all domain grants again under the same lock as publication.
    async fn recheck_domain_tools(&self) -> laravel::Result<()> {
        for (tool, path) in self.tools.lock().await.iter() {
            self.check_domain_tool(tool, path)
                .await
                .map_err(|error| laravel::Error::new(403, error))?;
        }
        Ok(())
    }

    async fn check_domain_tool(&self, tool: &str, path: &str) -> Result<(), ShellError> {
        use opencompany_authz::facts::Permission;
        let rule = crate::models::runtime::tool_permission(self.scope(), self.agent, tool)
            .await
            .map_err(|error| mounts::domain_error(path, error))?;
        if rule.is_some_and(|rule| {
            matches!(rule.permission, Permission::Deny) || rule.requires_approval
        }) {
            return Err(ShellError::new(
                "permission_denied",
                "The underlying domain operation requires a separate grant.",
                serde_json::json!({"path": path, "tool": tool}),
            ));
        }
        Ok(())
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

    fn scope(&self) -> &WorkspaceScope {
        self.context.scope
    }

    fn represented(&self) -> Option<&str> {
        self.context.on_behalf_of
    }
}
