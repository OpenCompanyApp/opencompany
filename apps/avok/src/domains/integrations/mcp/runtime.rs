//! Pinned MCP tools in one agent's workspace registry and the stale refresh job.

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use laravel::{
    container::Inject,
    queue::{Queueable, job},
    str::Uuid,
    time::Timestamp,
};
use mcp_client::{CallToolResponse, DefinitionHash};
use opencompany_ai::ToolDefinition;
use opencompany_authz::{facts::Permission, policy::ActionClass};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    domains::runtime::tools::{Tool, ToolContext, ToolRegistry, ToolSource, ToolSpec},
    models::{
        agents::grants, global_tables, integrations::mcp_vault, workspace_scope::WorkspaceScope,
    },
};

use super::{Input, Mcp, mcp, mutable, pins, snake};

const FRESH_SECONDS: i64 = 3600;

/// Bind each action name to its server ID so reusing a deleted server's slug
/// cannot inherit old agent grants. The full tool name is kept for the RPC.
pub(super) fn registry_name(slug: &str, server: &str, name: &str) -> String {
    let stem: String = slug
        .chars()
        .chain(['_'])
        .chain(name.chars())
        .filter(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || *ch == '_')
        .take(14)
        .collect();
    let digest = super::oauth_digest(&format!("{server}:{name}"));
    format!("mcp_{stem}__{}", &digest[..40])
}

/// Register only exact reviewed definitions granted to the agent in this
/// workspace. Every invocation still enters the shared policy and approval path.
pub(crate) async fn register(
    service: &Arc<Mcp>,
    scope: &WorkspaceScope,
    agent: &str,
    registry: &mut ToolRegistry,
) -> laravel::Result<()> {
    let rules = grants::grants(scope, agent).await?;
    let allowed: BTreeMap<_, _> = rules
        .iter()
        .filter(|rule| rule.permission == "allow" && rule.scope_type == "tool")
        .map(|rule| (rule.scope_key.as_str(), rule.requires_approval))
        .collect();
    if allowed.is_empty() {
        return Ok(());
    }
    for row in mcp::enabled_servers(scope).await? {
        let tools = pins::listed(&row);
        let Ok(pinned) = pins::pinned(&row) else {
            continue;
        };
        let Ok(diff) = pinned.diff(&tools) else {
            continue;
        };
        if row.auth_type == "oauth" && !row.oauth_configured {
            continue;
        }
        for tool in diff.callable() {
            let name = registry_name(&row.slug, &row.id, tool.name());
            let Some(requires_approval) = allowed.get(name.as_str()).copied() else {
                continue;
            };
            let definition = ToolDefinition {
                name,
                description: tool.description().unwrap_or_default().into(),
                parameters: mcp_client::translate(&Value::Object(tool.input_schema().clone())),
            };
            let _ = registry.register(Arc::new(RemoteTool {
                service: Arc::clone(service),
                server: row.id.clone(),
                remote_name: tool.name().into(),
                hash: tool.hash().clone(),
                revision: row.trust_revision,
                requires_approval,
                definition,
            }));
        }
    }
    Ok(())
}

/// One MCP call is tied to the exact approved schema and version used in its
/// runtime approval signature. Remote annotations do not affect its class.
struct RemoteTool {
    service: Arc<Mcp>,
    server: String,
    remote_name: String,
    hash: DefinitionHash,
    revision: Uuid,
    requires_approval: bool,
    definition: ToolDefinition,
}

#[async_trait]
impl Tool for RemoteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            definition: self.definition.clone(),
            action_class: ActionClass::ExternalSend,
            source: ToolSource::Mcp,
            model_visible: true,
            definition_revision: Some(format!("{}:{}", self.revision, self.hash)),
        }
    }

    async fn execute(&self, context: &ToolContext<'_>, arguments: Value) -> laravel::Result<Value> {
        match self.invoke(context, arguments).await {
            Ok(output) => Ok(output),
            Err(CallFailure::Blocked) => Ok(
                json!({"success": false, "text": "The MCP tool is unavailable or needs renewed approval."}),
            ),
            Err(CallFailure::Ambiguous) => Err(laravel::Error::msg(
                "The MCP call did not return a confirmed result.",
            )),
        }
    }
}

enum CallFailure {
    Blocked,
    Ambiguous,
}

impl RemoteTool {
    /// Fetch current definitions on the same connection as the call. A cache or
    /// approval for an old schema cannot authorize a different remote operation.
    async fn invoke(
        &self,
        context: &ToolContext<'_>,
        arguments: Value,
    ) -> Result<Value, CallFailure> {
        let scope = context.scope;
        let blocked = |_| CallFailure::Blocked;
        let row = mcp::load_server(scope, &self.server)
            .await
            .map_err(blocked)?;
        if !self.matches(&row) {
            return Err(CallFailure::Blocked);
        }
        let prior = mutable(&row).map_err(blocked)?;
        let (draft, server) = self
            .service
            .definition(Input::default(), Some(prior))
            .map_err(blocked)?;
        let client = self
            .service
            .scoped_client(scope, &row, &draft, &server)
            .await
            .map_err(blocked)?;
        let deadline = tokio::time::Instant::now() + server.timeout();
        let connection = tokio::time::timeout_at(deadline, client.connect(&server))
            .await
            .map_err(|_| CallFailure::Blocked)?
            .map_err(|_| CallFailure::Blocked)?;
        let result = async {
            let live = tokio::time::timeout_at(deadline, connection.list_tools()).await
                .map_err(|_| CallFailure::Blocked)?.map_err(|_| CallFailure::Blocked)?;
            if !live.iter().any(|tool| tool.name() == self.remote_name && *tool.hash() == self.hash) {
                return Err(CallFailure::Blocked);
            }
            let current = mcp::load_server(scope, &self.server).await.map_err(blocked)?;
            let agent = context.run.agent_id.as_deref().ok_or(CallFailure::Blocked)?;
            let permission = grants::tool_permission(scope, agent, &self.definition.name).await.map_err(blocked)?;
            if current.url != row.url || !self.matches(&current)
                || !permission.is_some_and(|rule| rule.permission == Permission::Allow && rule.requires_approval == self.requires_approval)
                || !context.checkpoint().await.map_err(blocked)? {
                return Err(CallFailure::Blocked);
            }
            let response = connection.call_tool(&self.remote_name, arguments.as_object().cloned())
                .await.map_err(|error| if error.outcome_unknown() { CallFailure::Ambiguous } else { CallFailure::Blocked })?;
            Ok(match response {
                CallToolResponse::Complete(result) => {
                    let result = mcp_client::result::normalize(&result);
                    json!({"success": result.success, "text": result.text, "raw": result.raw})
                }
                _ => json!({"success":false, "text":"The MCP server needs follow-up input or returned a task reference."}),
            })
        }.await;
        let _ = connection.close().await;
        result
    }

    fn matches(&self, row: &mcp::McpServer) -> bool {
        row.enabled
            && row.trust_revision == self.revision
            && (row.auth_type != "oauth" || row.oauth_configured)
            && pins::pinned(row).is_ok_and(|set| set.get(&self.remote_name) == Some(&self.hash))
    }
}

/// Include the pre-port slug when removing a server's grants.
pub(super) fn grant_names(row: &mcp::McpServer, remote: &str) -> [String; 2] {
    [
        registry_name(&row.slug, &row.id, remote),
        format!("mcp_{}__{}", row.slug, snake(remote)),
    ]
}

/// One stale server per queued job limits retries and isolates tenant failures.
#[derive(Serialize, Deserialize, Queueable)]
struct RefreshTools {
    workspace: Uuid,
    server: String,
}

#[job(name = "opencompany.mcp.refresh_tools", retry_for = 15.minutes(), timeout = 6.minutes())]
impl RefreshTools {
    async fn handle(self, service: Inject<Mcp>) -> laravel::Result<()> {
        let scope = WorkspaceScope::new(self.workspace);
        if mcp::enabled_servers(&scope)
            .await?
            .iter()
            .any(|row| row.id == self.server && stale(row))
        {
            service.discover(&scope, &self.server).await?;
        }
        Ok(())
    }
}

fn stale(row: &mcp::McpServer) -> bool {
    (row.auth_type != "oauth" || row.oauth_configured)
        && row
            .tools_discovered_at
            .is_none_or(|last| last.as_second() < Timestamp::now().as_second() - FRESH_SECONDS)
}

/// The hourly scheduler separates its installation worklist from each
/// workspace's authorized job inputs. Calls never run in the scheduler.
pub(crate) async fn queue_refresh() -> laravel::Result<()> {
    for workspace in global_tables::mcp_maintenance_workspaces().await? {
        let scope = WorkspaceScope::new(workspace);
        mcp_vault::purge_expired(&scope).await?;
        for row in mcp::enabled_servers(&scope)
            .await?
            .into_iter()
            .filter(stale)
        {
            RefreshTools {
                workspace,
                server: row.id,
            }
            .dispatch()
            .await?;
        }
    }
    Ok(())
}
