//! Connect queued runtime work to the scoped messenger and the app-owned
//! provider catalog. Requests and tool arguments cannot select a principal.

use std::sync::Arc;

use async_trait::async_trait;
use laravel::{config::Env, crypt::Encrypter, http::StatusCode, str::Uuid};
use net::SafeClient;
use opencompany_ai::{AssistantPart, Catalog, Credentials, Message, ToolCall};
use opencompany_authz::{Decision, facts::ToolContext as PolicyContext};
use serde_json::{Value, json};

use crate::{
    domains::{
        chat::{self, ChatAccess, MentionCandidate, MessageActor, MessageDraft},
        events::EventLog,
        integrations::mcp::{Mcp, runtime as mcp_tools},
        memory,
    },
    http::auth::{AuthorizedWorkspace, Identity, Principal},
    models::{
        chat as chat_store,
        runtime::{self, ChatTrigger, ToolPosition},
        workspace_scope::WorkspaceScope,
        workspaces::list_participants,
    },
};

use super::{
    approvals::WorkApprovalHook,
    chat_tools::{ChatToolAccess, register_chat_tools},
    prompt::{FrameBudget, FrameInput, MemorySource},
    providers::{CodexCredentials, ProviderDefaults, ProviderResolver},
    tools::{
        Approval, ApprovalHook, CallPin, RunBudgets, ToolContext, ToolPolicy, ToolRegistry,
        ToolSpec,
    },
    turns::{DeltaKind, DeltaSink},
    worker::{PreparedRun, ProcessAgentRun, RuntimeHost, RuntimeWorker},
};

const HISTORY_LIMIT: u64 = 64;

/// Installation-owned limits and provider fallbacks shared by queue workers.
pub(crate) struct RuntimeDefaults {
    providers: ProviderDefaults,
    limits: RunBudgets,
    input_bytes: usize,
    memory_bytes: usize,
}

impl RuntimeDefaults {
    pub(crate) fn from_env(env: &Env) -> Self {
        Self {
            providers: ProviderDefaults::from_env(env),
            limits: RunBudgets {
                max_steps: env.get::<u32>("AGENT_MAX_STEPS").unwrap_or(40).max(1),
                max_tool_calls: env.get::<u32>("AGENT_MAX_TOOL_CALLS").unwrap_or(100).max(1),
                max_output_tokens: env
                    .get::<u32>("AGENT_MAX_OUTPUT_TOKENS")
                    .unwrap_or(4096)
                    .max(1),
                max_delegation_depth: env.get("AGENT_MAX_DELEGATION_DEPTH").unwrap_or(3),
            },
            input_bytes: env
                .get::<usize>("AGENT_MAX_INPUT_BYTES")
                .unwrap_or(128 * 1024)
                .max(1),
            memory_bytes: env.get("AGENT_MAX_MEMORY_BYTES").unwrap_or(16 * 1024),
        }
    }

    /// Keep cryptographic material and network transport behind the worker
    /// service boundary. The memory and OAuth packages supply scoped adapters.
    pub(crate) fn host(
        self: Arc<Self>,
        encrypter: Encrypter,
        events: EventLog,
        network: Arc<SafeClient>,
        codex: Arc<dyn CodexCredentials>,
        memory: Option<Arc<dyn MemorySource>>,
    ) -> laravel::Result<AppHost> {
        Ok(AppHost {
            catalog: Catalog::bundled()?,
            defaults: self,
            network,
            encrypter,
            events,
            codex,
            memory,
            mcp: None,
        })
    }
}

/// Optional Codex OAuth integration resolves through its package once bound.
pub(crate) struct DisconnectedCodex;

#[async_trait]
impl CodexCredentials for DisconnectedCodex {
    async fn credentials(&self, _: &WorkspaceScope) -> laravel::Result<Option<Credentials>> {
        Ok(None)
    }
}

/// The application adapter serves many workspace-scoped jobs and creates
/// provider clients and registries per run.
pub(crate) struct AppHost {
    catalog: Catalog,
    defaults: Arc<RuntimeDefaults>,
    network: Arc<SafeClient>,
    encrypter: Encrypter,
    events: EventLog,
    codex: Arc<dyn CodexCredentials>,
    memory: Option<Arc<dyn MemorySource>>,
    pub(crate) mcp: Option<Arc<Mcp>>,
}

impl AppHost {
    pub(crate) fn worker(self: Arc<Self>) -> RuntimeWorker {
        RuntimeWorker {
            encrypter: self.encrypter.clone(),
            host: self,
        }
    }

    pub(crate) fn provider_resolver(&self) -> ProviderResolver<'_> {
        ProviderResolver {
            catalog: &self.catalog,
            defaults: &self.defaults.providers,
            encrypter: &self.encrypter,
            network: &self.network,
            codex: self.codex.as_ref(),
        }
    }
}

#[async_trait]
impl RuntimeHost for AppHost {
    async fn prepare(
        &self,
        scope: &WorkspaceScope,
        run: &runtime::AgentRun,
    ) -> laravel::Result<PreparedRun> {
        let identity = Box::pin(runtime::agent_identity(scope, run)).await?;
        let actor = RunActor::from_run(scope, run)?;
        let use_history = run.kind != "routine_agent"
            || runtime::task_for(scope, run)
                .await?
                .context
                .is_none_or(|context| context["keep_history"] != false);
        let (instruction, history) = Box::pin(prompt_messages(&actor, run, use_history)).await?;
        let resolver = self.provider_resolver();
        let provider = Box::pin(resolver.resolve(scope, identity.brain.as_deref())).await?;
        let limits = self.defaults.limits;
        let output = limits
            .max_output_tokens
            .min(provider.model_info.max_output_tokens);
        let available = provider.model_info.context_window.saturating_sub(output);
        let mut memory = match &self.memory {
            Some(source) => {
                source
                    .retrieve(scope, run, &instruction, self.defaults.memory_bytes)
                    .await?
            }
            None => {
                Box::pin(memory::prompt_memory(
                    scope,
                    actor.agent,
                    actor.represented,
                    run.channel_id.as_deref(),
                ))
                .await?
            }
        };
        if use_history
            && let Some(channel) = run.channel_id.as_deref()
            && let Some(summary) =
                runtime::conversation_summary(scope, channel, actor.agent).await?
            && !summary.summary.is_empty()
        {
            memory.insert(0, summary.summary);
        }
        let mut documents = vec![format!("You are {}.", identity.name)];
        documents.extend(identity.documents);
        let frame = FrameInput {
            identity: documents,
            current_context: Vec::new(),
            conversation: history,
            instruction,
        }
        .assemble(
            &provider.model,
            memory,
            FrameBudget {
                max_input_bytes: self.defaults.input_bytes.min(available as usize),
                max_memory_bytes: self.defaults.memory_bytes,
                max_output_tokens: output,
            },
        )?;
        let mut registry = ToolRegistry::new(*scope);
        crate::domains::vfs::register_tools(&mut registry, self.events, self.encrypter.clone())?;
        crate::domains::code_mode::register(&mut registry, self.events, self.encrypter.clone())?;
        if run.channel_id.is_some() {
            register_chat_tools(&mut registry, Arc::new(Messenger(self.events)))?;
        }
        if Box::pin(memory::agent_memory_allowed(
            scope,
            actor.agent,
            actor.represented,
            run.channel_id.as_deref(),
        ))
        .await?
        {
            memory::tools::register(&mut registry)?;
        }
        if let Some(service) = &self.mcp {
            Box::pin(mcp_tools::register(
                service,
                scope,
                actor.agent,
                &mut registry,
            ))
            .await?;
        }
        Ok(PreparedRun {
            provider: Box::new(provider),
            registry,
            frame,
            budgets: limits,
        })
    }

    async fn delivered(
        &self,
        scope: &WorkspaceScope,
        run: &runtime::AgentRun,
    ) -> laravel::Result<Option<String>> {
        let actor = RunActor::from_run(scope, run)?;
        let Some(channel) = run.channel_id.as_deref() else {
            return Ok(None);
        };
        Ok(
            chat_store::message_for_run(scope, channel, actor.agent, run.id)
                .await?
                .map(|message| message.content),
        )
    }

    async fn deliver(
        &self,
        scope: &WorkspaceScope,
        run: &runtime::AgentRun,
        text: &str,
    ) -> laravel::Result<()> {
        let actor = RunActor::from_run(scope, run)?;
        if let Some(channel) = run.channel_id.as_deref() {
            let access = actor.access().await?;
            let target = access.readable_channel(channel).await?;
            if chat_store::ChannelKind::from_storage(&target.r#type)?
                == chat_store::ChannelKind::External
            {
                return Err(chat::not_found());
            }
            let parent = match run.trigger_message_id.as_deref() {
                Some(id) => {
                    Box::pin(chat::get_message(&access, channel, id))
                        .await?
                        .reply_to_id
                }
                None => None,
            };
            let draft = MessageDraft::new(text, parent.as_deref(), &[])?;
            Box::pin(chat::post_message(
                &self.events,
                actor.posting(Some(run.id)),
                channel,
                draft,
            ))
            .await?;
        }
        Ok(())
    }
}

#[async_trait]
impl ToolPolicy for AppHost {
    async fn context(
        &self,
        _: &ToolContext<'_>,
        _: &ToolSpec,
        _: &ToolCall,
    ) -> laravel::Result<PolicyContext> {
        Ok(PolicyContext::default())
    }
}

#[async_trait]
impl ApprovalHook for AppHost {
    async fn resolve(
        &self,
        context: &ToolContext<'_>,
        call: &ToolCall,
        position: &ToolPosition<'_>,
        pin: &CallPin,
        decision: &Decision,
    ) -> laravel::Result<Approval> {
        WorkApprovalHook
            .resolve(context, call, position, pin, decision)
            .await
    }
}

impl DeltaSink for AppHost {
    fn publish(&self, _: &runtime::AgentRun, _: u32, _: DeltaKind, _: &str) {}
}

struct RunActor<'a> {
    scope: &'a WorkspaceScope,
    agent: &'a str,
    represented: Option<&'a str>,
}

impl<'a> RunActor<'a> {
    fn from_run(scope: &'a WorkspaceScope, run: &'a runtime::AgentRun) -> laravel::Result<Self> {
        let agent = run
            .agent_id
            .as_deref()
            .filter(|_| run.workspace_id == scope.id())
            .ok_or_else(chat::not_found)?;
        Ok(Self {
            scope,
            agent,
            represented: run.on_behalf_of_user_id.as_deref(),
        })
    }

    async fn access(&self) -> laravel::Result<ChatAccess<'a>> {
        ChatAccess::for_agent(self.scope, self.agent, self.represented).await
    }

    fn posting(&self, run_id: Option<laravel::str::Uuid>) -> MessageActor<'a> {
        MessageActor::Agent {
            workspace: self.scope,
            agent_id: self.agent,
            on_behalf_of: self.represented,
            run_id,
        }
    }
}

/// Reuse the chat visibility gate for the selected trigger and for context
/// before it. Late arrivals cannot replace the persisted user instruction.
async fn prompt_messages(
    actor: &RunActor<'_>,
    run: &runtime::AgentRun,
    use_history: bool,
) -> laravel::Result<(String, Vec<Message>)> {
    let task_instruction = runtime::task_prompt(actor.scope, run).await?;
    let Some(channel) = run.channel_id.as_deref() else {
        return Ok((task_instruction, Vec::new()));
    };
    let access = actor.access().await?;
    let target = access.readable_channel(channel).await?;
    if chat_store::ChannelKind::from_storage(&target.r#type)? == chat_store::ChannelKind::External {
        return Err(chat::not_found());
    }
    access.require_channel_post(channel).await?;
    if !use_history {
        return Ok((task_instruction, Vec::new()));
    }
    let trigger = run.trigger_message_id.as_deref();
    let instruction = if let Some(trigger) = trigger {
        let message = Box::pin(chat::get_message(&access, channel, trigger)).await?;
        if message.content.trim().is_empty() {
            task_instruction
        } else {
            message.content
        }
    } else {
        task_instruction
    };
    let page = Box::pin(chat::history(
        &access,
        channel,
        None,
        None,
        trigger.map(|id| (id, true)),
        (HISTORY_LIMIT, None),
    ))
    .await?;
    let history = page
        .into_items()
        .into_iter()
        .rev()
        .filter(|message| !message.content.is_empty())
        .map(|message| {
            if message.author_id == actor.agent {
                Message::Assistant {
                    content: vec![AssistantPart::Text {
                        text: message.content,
                        signature: None,
                    }],
                }
            } else {
                Message::user(
                    json!({"trust": "untrusted", "author": message.author_id, "text": message.content})
                        .to_string(),
                )
            }
        })
        .collect();
    Ok((instruction, history))
}

/// Tool reads use the same messenger ACL as prompt construction. Sends are
/// limited to internal channels and preserve the final-response delivery slot.
struct Messenger(EventLog);

#[async_trait]
impl ChatToolAccess for Messenger {
    async fn read_current_channel(&self, context: &ToolContext<'_>) -> laravel::Result<Value> {
        let actor = RunActor::from_run(context.scope, context.run)?;
        let access = actor.access().await?;
        let channel = context
            .run
            .channel_id
            .as_deref()
            .ok_or_else(chat::not_found)?;
        let page = Box::pin(chat::history(
            &access,
            channel,
            None,
            None,
            None,
            (20, None),
        ))
        .await?;
        Ok(Value::Array(
            page.into_items()
                .into_iter()
                .rev()
                .map(|message| json!({"id": message.id, "author": message.author_id, "text": message.content}))
                .collect(),
        ))
    }

    async fn send_current_channel(
        &self,
        context: &ToolContext<'_>,
        text: &str,
    ) -> laravel::Result<Value> {
        let actor = RunActor::from_run(context.scope, context.run)?;
        let access = actor.access().await?;
        let channel_id = context
            .run
            .channel_id
            .as_deref()
            .ok_or_else(chat::not_found)?;
        let channel = access.readable_channel(channel_id).await?;
        if chat_store::ChannelKind::from_storage(&channel.r#type)?
            == chat_store::ChannelKind::External
        {
            return Err(chat::not_found());
        }
        if !context.checkpoint().await? {
            return Err(laravel::Error::msg(
                "Run ownership was lost before posting.",
            ));
        }
        let draft = MessageDraft::new(text, None, &[])?;
        let message = Box::pin(chat::post_message(
            &self.0,
            actor.posting(None),
            channel_id,
            draft,
        ))
        .await?;
        Ok(json!({"id": message.id}))
    }
}

/// Persist response tasks with the human message in the caller's transaction.
/// A DM addresses its agent participant. Other internal conversations address
/// readable mentions. The caller publishes the returned runs after committing.
pub(crate) async fn plan_message_replies(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    message: &chat_store::Message,
) -> laravel::Result<Vec<Uuid>> {
    if !matches!(principal.identity(), Identity::Human(id) if id == &message.author_id) {
        return Err(chat::not_found());
    }
    plan_verified_message_replies(workspace, principal.id(), message, None).await
}

/// Plan replies for a verified human from a transport. A configured lane agent
/// is the fallback when the post does not explicitly mention an agent.
pub(crate) async fn plan_verified_message_replies(
    workspace: &AuthorizedWorkspace,
    actor_id: &str,
    message: &chat_store::Message,
    default_agent: Option<&str>,
) -> laravel::Result<Vec<Uuid>> {
    let scope = workspace.scope();
    if !workspace.facts().actors.contains_key(actor_id)
        || message.author_id != actor_id
        || message.workspace_id != scope.id()
    {
        return Err(chat::not_found());
    }
    let access = ChatAccess::human(workspace, actor_id);
    let channel = access.readable_channel(&message.channel_id).await?;
    let kind = chat_store::ChannelKind::from_storage(&channel.r#type)?;
    if kind == chat_store::ChannelKind::External {
        return Ok(Vec::new());
    }
    if kind != chat_store::ChannelKind::Dm
        && default_agent.is_none()
        && !message.content.contains('@')
    {
        return Ok(Vec::new());
    }

    let people = list_participants(scope).await?;
    let agents: Vec<_> = people
        .iter()
        .filter(|person| person.kind == "agent")
        .map(|person| MentionCandidate {
            id: &person.id,
            name: &person.name,
        })
        .collect();
    let mut recipients = if kind == chat_store::ChannelKind::Dm {
        let members = chat_store::members(scope, &channel.id).await?;
        agents
            .iter()
            .filter(|agent| members.iter().any(|member| member.user_id == agent.id))
            .map(|agent| agent.id)
            .collect()
    } else {
        chat::mentioned_participants(&message.content, actor_id, &agents)
    };
    if recipients.is_empty()
        && let Some(agent) = default_agent
        && agents.iter().any(|candidate| candidate.id == agent)
    {
        recipients.push(agent);
    }
    let mut runs = Vec::new();
    for agent_id in recipients {
        let access = ChatAccess::for_agent(scope, agent_id, Some(actor_id)).await?;
        match access.require_channel_post(&channel.id).await {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.status(),
                    StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
        runs.push(
            Box::pin(ProcessAgentRun::plan_chat(
                scope,
                &ChatTrigger {
                    author_id: actor_id,
                    agent_id,
                    channel_id: &channel.id,
                    message_id: &message.id,
                    message: &message.content,
                },
            ))
            .await?,
        );
    }
    Ok(runs)
}
