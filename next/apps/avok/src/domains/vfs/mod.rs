//! Workspace VFS host. Mount adapters translate virtual names into domain calls,
//! and the facade is the single audited boundary used by the shell and tools.

mod agents;
mod audit;
mod catalog;
mod channels;
mod docs;
mod host;
mod lists;
mod mounts;
mod tables;
mod tools;
mod workspace;

pub use tools::register_tools;

use crate::{domains::runtime::tools::ToolContext, models::workspace_scope::WorkspaceScope};
use vfs_shell::ShellError;

/// Borrow the persisted runtime identity for the lifetime of an invocation.
/// The binding contains no IDs derived from model-supplied arguments.
pub(super) struct Binding<'a> {
    context: &'a ToolContext<'a>,
    agent: &'a str,
}

impl<'a> Binding<'a> {
    fn new(context: &'a ToolContext<'a>) -> Result<Self, ShellError> {
        let agent = context
            .run
            .agent_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| ShellError::invalid("VFS requires an active agent."))?;
        let binding = Self { context, agent };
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

    fn scope(&self) -> &WorkspaceScope {
        self.context.scope
    }

    fn represented(&self) -> Option<&str> {
        self.context.on_behalf_of
    }
}
