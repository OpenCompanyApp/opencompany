//! Govern agent provisioning, profile edits, identity and access grants.
//! Each durable change and its audit/event records commit together.

mod access;
pub(crate) mod avatar;
pub(crate) mod catalog;
mod overview;
pub(crate) mod resources;
pub(crate) mod tools;
pub(crate) mod virtual_files;

pub(crate) use access::AgentAccess;
pub(crate) use overview::overview;

use std::collections::BTreeSet;

use laravel::http::StatusCode;
use opencompany_authz::facts::Context;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    domains::{
        chat::{self, ChatAccess, invalid, not_found, valid_id},
        events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog, EventRoute},
    },
    http::api_v1::{ErrorCode, problem},
    models::{
        agents::{
            self, Agent, NewAgent, ProfileChanges,
            grants::{self, GrantInput},
            identity, receipts,
        },
        chat as chat_records,
        workspaces::participant,
    },
};

use catalog::AgentCatalog;

/// Provisioning fields after HTTP shape validation.
#[derive(Serialize)]
pub(crate) struct CreateAgent {
    pub name: String,
    pub agent_type: String,
    pub brain: String,
    pub current_task: Option<String>,
    pub manager_id: Option<String>,
    pub is_ephemeral: bool,
    pub identity: [Option<String>; 3],
}

/// Create a managed account and all required collaboration surfaces exactly
/// once per authorized intent, even across instances or lost responses.
pub(crate) async fn provision(
    access: &AgentAccess<'_>,
    catalog: &AgentCatalog,
    log: &EventLog,
    input: CreateAgent,
    key: &str,
) -> laravel::Result<Value> {
    let scope = access.workspace.scope();
    let actor = access.principal.id();
    let fingerprint = hex::encode(Sha256::digest(serde_json::to_vec(&input)?));
    scope
        .serialize(async || {
            if let Some(manager) = &input.manager_id {
                participant(scope, manager).await?.ok_or_else(not_found)?;
            }
            let context = Context::AgentCreate {
                manager_id: input.manager_id.clone(),
            };
            if let Err(denial) = access.authorize("agent.create", None, context).await? {
                return Ok(Err(denial));
            }
            if let Some(receipt) = receipts::receipt(scope, actor, key).await? {
                if receipt.fingerprint != fingerprint {
                    return Ok(Err(problem(
                        StatusCode::CONFLICT,
                        ErrorCode::Conflict,
                        "This idempotency key was already used for a different request.",
                    )));
                }
                return Ok(Ok(receipt.response));
            }

            catalog.validate(scope, &input.brain).await?;
            let agent = provision_profile(scope, actor, &input).await?;
            chat::open_direct(&ChatAccess::human(access.workspace, actor), &agent.id).await?;
            chat::join_general(scope, &agent.id).await?;
            changed(access, log, &agent).await?;
            let response = resources::agent(&agent);
            receipts::save(scope, actor, key, &fingerprint, response.clone()).await?;
            Ok(Ok(response))
        })
        .await?
}

/// Insert the reusable profile and identity portion of provisioning. Callers
/// hold the workspace's agent creation lock and bind all writes to one transaction.
pub(crate) async fn provision_profile(
    scope: &crate::models::workspace_scope::WorkspaceScope,
    actor: &str,
    input: &CreateAgent,
) -> laravel::Result<Agent> {
    let avatar = avatar::url(&input.name);
    let agent_type = input.agent_type.replace('_', "-");
    let agent = agents::insert_agent(
        scope,
        NewAgent {
            name: &input.name,
            agent_type: &agent_type,
            brain: &input.brain,
            current_task: input.current_task.as_deref(),
            manager_id: input.manager_id.as_deref().unwrap_or(actor),
            is_ephemeral: input.is_ephemeral,
            avatar: Some(&avatar),
        },
    )
    .await?;
    let identity_text = format!(
        "# Identity\n\n- **Name**: {}\n- **Type**: {}\n- **Emoji**: 🤖\n\n## Personality\n\nHelpful, focused, and efficient. Communicates clearly and concisely.\n\n## Core Values\n\n- Be helpful and accurate in all responses\n- Respect user privacy and confidentiality\n- Admit uncertainty when unsure\n- Stay focused on the task at hand\n\n## Communication Style\n\n- Use clear, professional language\n- Be direct without being curt\n- Format responses for readability\n- Tailor complexity to the audience",
        agent.name, agent_type
    );
    let defaults = [
        identity_text.as_str(),
        "# Operating Instructions\n\n## User Context\n\nInformation about users you work with.\n\n## Agent Network\n\nOther agents in the workspace and how to collaborate with them.\n\n## Tool Guidelines\n\nBest practices for available tools and integrations.",
        "# Memory\n\n## Core Knowledge\n\n(Important persistent facts you should always remember)\n\n## People\n\n(Notes about users and other agents you interact with)\n\n## Topics\n\n(References to detailed knowledge files)",
    ];
    let text = std::array::from_fn(|index| input.identity[index].as_deref().unwrap_or(defaults[index]));
    let root = identity::provision(scope, &agent, actor, text).await?;
    let agent = agents::attach_identity(scope, &agent, &root).await?;
    for doc in identity::files(scope, &agent).await? {
        crate::domains::memory::queue_document(scope, &doc).await?;
    }
    Ok(agent)
}

/// Resolve a visible agent in the authorized workspace or conceal the ID.
pub(crate) async fn read(access: &AgentAccess<'_>, id: &str) -> laravel::Result<Agent> {
    if !valid_id(id) {
        return Err(not_found());
    }
    let agent = agents::find_agent(access.workspace.scope(), id)
        .await?
        .ok_or_else(not_found)?;
    access.authorize("agent.read", Some(&agent), Context::None).await??;
    Ok(agent)
}

/// Read the prompt and memory files of a visible agent. Only its manager and
/// workspace admins may.
pub(crate) async fn identity_files(access: &AgentAccess<'_>, id: &str) -> laravel::Result<Vec<identity::IdentityDoc>> {
    let agent = read(access, id).await?;
    access
        .authorize("agent.read_identity", Some(&agent), Context::None)
        .await??;
    identity::files(access.workspace.scope(), &agent).await
}

/// Check manager authority under the target lock and audit actual reassignments.
pub(crate) async fn edit_profile(
    access: &AgentAccess<'_>,
    catalog: &AgentCatalog,
    log: &EventLog,
    id: &str,
    input: ProfileChanges,
) -> laravel::Result<Agent> {
    let scope = access.workspace.scope();
    scope
        .serialize(async || {
            let agent = locked(access, id).await?;
            if let Some(Some(manager)) = &input.manager_id {
                if manager == id {
                    return Err(invalid("manager_id", "An agent cannot manage itself."));
                }
                participant(scope, manager).await?.ok_or_else(not_found)?;
            }
            if let Err(denial) = access.authorize("agent.update", Some(&agent), Context::None).await? {
                return Ok(Err(denial));
            }
            let reassigning = input.manager_id.as_ref().is_some_and(|next| *next != agent.manager_id);
            if reassigning
                && let Err(denial) = access
                    .authorize("agent.reassign_manager", Some(&agent), Context::None)
                    .await?
            {
                return Ok(Err(denial));
            }
            if let Some(brain) = &input.brain {
                catalog.validate(scope, brain).await?;
            }
            let updated = agents::write_profile(scope, &agent, input).await?;
            if reassigning {
                access
                    .record_change(
                        "agent.manager.reassign",
                        &updated,
                        json!({"before": agent.manager_id, "after": updated.manager_id}),
                    )
                    .await?;
            }
            if updated.status != agent.status || updated.current_task != agent.current_task {
                let payload = json!({"id": updated.id, "status": updated.status, "current_task": updated.current_task});
                append_event(
                    access,
                    log,
                    &updated.id,
                    "agent.status.updated",
                    payload,
                    Some(EventRoute::AgentStatus),
                )
                .await?;
            }
            changed(access, log, &updated).await?;
            Ok(Ok(updated))
        })
        .await?
}

/// Remove the identity and DM pair lookup transactionally. A retained
/// history reference aborts the transaction and preserves every record.
pub(crate) async fn remove(access: &AgentAccess<'_>, log: &EventLog, id: &str) -> laravel::Result<()> {
    let scope = access.workspace.scope();
    scope
        .serialize(async || {
            let agent = locked(access, id).await?;
            if let Err(denial) = access.authorize("agent.delete", Some(&agent), Context::None).await? {
                return Ok(Err(denial));
            }
            chat_records::lock_dm_creation(scope).await?;
            chat_records::remove_direct_pairs(scope, id).await?;
            identity::remove_tree(scope, &agent, access.principal.id()).await?;
            agents::remove_agent(scope, &agent).await?;
            changed(access, log, &agent).await?;
            Ok(Ok(()))
        })
        .await?
}

/// Replace one prompt slot after evaluating manager authority.
pub(crate) async fn replace_identity(
    access: &AgentAccess<'_>,
    log: &EventLog,
    id: &str,
    kind: &str,
    content: &str,
) -> laravel::Result<identity::IdentityDoc> {
    let title = match kind {
        "identity" => "IDENTITY.md",
        "instructions" => "INSTRUCTIONS.md",
        "memory" => "MEMORY.md",
        _ => return Err(not_found()),
    };
    let scope = access.workspace.scope();
    scope
        .serialize(async || {
            let agent = locked(access, id).await?;
            if let Err(denial) = access
                .authorize("agent.update_identity", Some(&agent), Context::None)
                .await?
            {
                return Ok(Err(denial));
            }
            let doc = identity::replace_file(scope, &agent, title, content)
                .await?
                .ok_or_else(not_found)?;
            changed(access, log, &agent).await?;
            crate::domains::memory::queue_document(scope, &doc).await?;
            Ok(Ok(doc))
        })
        .await?
}

/// Validate permission targets in the path workspace, then atomically replace
/// a grant collection and append its before/after security snapshot.
pub(crate) async fn replace_grants(
    access: &AgentAccess<'_>,
    catalog: &AgentCatalog,
    log: &EventLog,
    id: &str,
    kind: &str,
    values: Vec<GrantInput>,
) -> laravel::Result<()> {
    let scope = access.workspace.scope();
    scope
        .serialize(async || {
            let agent = locked(access, id).await?;
            if let Err(denial) = access
                .authorize("agent.update_grants", Some(&agent), Context::None)
                .await?
            {
                return Ok(Err(denial));
            }
            let values = if kind == "integration" {
                let apps = agents::integration_keys(scope)
                    .await?
                    .into_iter()
                    .filter(|key| catalog.catalog.provider(key).is_none())
                    .collect::<BTreeSet<_>>();
                let chosen = values.into_iter().map(|value| value.key).collect::<BTreeSet<_>>();
                if !chosen.is_subset(&apps) {
                    return Err(invalid("keys", "Select an integration from the workspace catalog."));
                }
                apps.into_iter()
                    .map(|key| GrantInput {
                        allow: chosen.contains(&key),
                        key,
                        requires_approval: false,
                    })
                    .collect()
            } else {
                for value in &values {
                    let exists = match kind {
                        "tool" => true,
                        "channel" => chat_records::channel(scope, &value.key).await?.is_some(),
                        "folder" => identity::folder_exists(scope, &value.key).await?,
                        "file_folder" => {
                            value.key == "*" || crate::models::files::folder_exists(scope, &value.key).await?
                        }
                        _ => return Err(not_found()),
                    };
                    if !exists {
                        return Err(not_found());
                    }
                }
                values
            };
            let (before, after) = grants::replace(scope, &agent, kind, values).await?;
            access
                .record_change(
                    "agent.grants.replace",
                    &agent,
                    json!({"scope_type": kind, "before": before, "after": after}),
                )
                .await?;
            changed(access, log, &agent).await?;
            Ok(Ok(()))
        })
        .await?
}

async fn locked(access: &AgentAccess<'_>, id: &str) -> laravel::Result<Agent> {
    if !valid_id(id) {
        return Err(not_found());
    }
    agents::lock_agent(access.workspace.scope(), id)
        .await?
        .ok_or_else(not_found)
}

async fn changed(access: &AgentAccess<'_>, log: &EventLog, agent: &Agent) -> laravel::Result<()> {
    append_event(access, log, &agent.id, "agent.updated", json!({"id": agent.id}), None).await
}

async fn append_event(
    access: &AgentAccess<'_>,
    log: &EventLog,
    agent: &str,
    kind: &str,
    payload: Value,
    route: Option<EventRoute>,
) -> laravel::Result<()> {
    let id_error = |_| laravel::Error::msg("Invalid agent event identity.");
    let mut event = EventEnvelope::new(
        kind.parse()
            .map_err(|_| laravel::Error::msg("Invalid agent event type."))?,
        "agents".parse().map_err(id_error)?,
        Actor {
            kind: ActorType::Human,
            id: Some(access.principal.id().parse().map_err(id_error)?),
        },
        EventAudience::Workspace,
    );
    event.subject = Some(agent.to_owned());
    event.public_payload = Some(payload);
    event.route = route;
    log.append_current(access.workspace.scope(), event).await?;
    Ok(())
}
