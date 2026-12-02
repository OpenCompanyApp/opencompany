//! Translate scoped conversation rows to the identity engine's policy facts.

use laravel::{http::StatusCode, validation::InvalidInput};
use opencompany_authz::{
    Effect, Facts, Request, decide,
    facts::{
        Channel as ChannelFacts, ChannelRole as RoleFacts, ChannelType, Context, Resource,
        ResourceKind,
    },
};

use crate::{
    http::{
        api_v1::{ApiError, ErrorCode, ErrorEnvelope},
        auth::{AuthorizedWorkspace, runtime_facts},
    },
    models::{
        chat::{self, Channel, ChannelKind},
        workspace_scope::WorkspaceScope,
    },
};

/// Identity-issued workspace facts plus the acting and represented principals.
/// Resource facts are loaded from the scoped repositories at the point of use.
pub struct ChatAccess<'a> {
    scope: &'a WorkspaceScope,
    actor_id: &'a str,
    on_behalf_of: Option<&'a str>,
    facts: Facts,
}

impl<'a> ChatAccess<'a> {
    /// Use the acting subject from the identity that granted workspace access.
    /// HTTP and verified signed downloads use the same resource checks.
    pub fn human(workspace: &'a AuthorizedWorkspace, actor_id: &'a str) -> Self {
        Self {
            scope: workspace.scope(),
            actor_id,
            on_behalf_of: None,
            facts: workspace.facts().clone(),
        }
    }

    /// Load current identity facts for trusted runtime work in this workspace.
    /// Callers supply the agent and represented human from the admitted run.
    /// Every channel operation still applies the engine to its own resource.
    pub async fn for_agent(
        scope: &'a WorkspaceScope,
        actor_id: &'a str,
        on_behalf_of: Option<&'a str>,
    ) -> laravel::Result<Self> {
        let facts = runtime_facts(scope, actor_id, on_behalf_of).await?;
        Ok(Self {
            scope,
            actor_id,
            on_behalf_of,
            facts,
        })
    }

    /// Reuse an actor and principal snapshot resolved by another trusted
    /// workspace domain before checking a channel reference.
    pub(crate) fn from_facts(
        scope: &'a WorkspaceScope,
        actor_id: &'a str,
        on_behalf_of: Option<&'a str>,
        facts: &Facts,
    ) -> Self {
        Self {
            scope,
            actor_id,
            on_behalf_of,
            facts: facts.clone(),
        }
    }

    /// The authorized repository scope. Callers must also check channel policy.
    pub fn scope(&self) -> &WorkspaceScope {
        self.scope
    }

    /// Identity of the caller for ownership and audit.
    pub fn actor_id(&self) -> &str {
        self.actor_id
    }

    /// Resolve a channel and apply the shared visibility decision before
    /// looking up children. Conceal missing and invisible channels identically.
    pub async fn readable_channel(&self, id: &str) -> laravel::Result<Channel> {
        require_id(id)?;
        let channel = chat::channel(self.scope, id).await?.ok_or_else(not_found)?;
        let facts = self.channel_facts(&channel).await?;
        self.require_read(id, facts)?;
        Ok(channel)
    }

    /// Check channel visibility under the lock shared by writes and membership
    /// changes. Call in a transaction and keep it open for the entire mutation.
    pub(super) async fn lock_readable(&self, id: &str) -> laravel::Result<(Channel, ChannelFacts)> {
        require_id(id)?;
        let channel = chat::lock_channel(self.scope, id)
            .await?
            .ok_or_else(not_found)?;
        let facts = self.channel_facts(&channel).await?;
        self.require_read(id, facts.clone())?;
        Ok((channel, facts))
    }

    /// Select visible channels using the same engine as direct reads. Filtering
    /// occurs before pagination so hidden rows cannot affect page cardinality.
    pub async fn readable_channels(
        &self,
        kind: Option<ChannelKind>,
        provider: Option<&str>,
    ) -> laravel::Result<Vec<Channel>> {
        let mut readable = Vec::new();
        for channel in chat::channel_candidates(self.scope, kind, provider).await? {
            let resource = ResourceKind::Channel(self.channel_facts(&channel).await?);
            if self
                .decision("channel.read", Some((&channel.id, resource)), Context::None)
                .effect
                == Effect::Allow
            {
                readable.push(channel);
            }
        }
        Ok(readable)
    }

    /// Resolve post permission without locking, for checks before writing file
    /// bytes or publishing a transient update.
    pub async fn require_channel_post(&self, id: &str) -> laravel::Result<()> {
        require_id(id)?;
        let channel = chat::channel(self.scope, id).await?.ok_or_else(not_found)?;
        let facts = self.channel_facts(&channel).await?;
        self.require_read(id, facts.clone())?;
        self.require_post(id, facts)
    }

    /// Apply a channel action to the same snapshot used for visibility.
    pub(super) fn require_post(&self, id: &str, facts: ChannelFacts) -> laravel::Result<()> {
        self.authorize(
            "channel.post",
            Some((id, ResourceKind::Channel(facts))),
            Context::None,
        )
    }

    /// Apply channel visibility to a policy snapshot already held under lock.
    pub(super) fn require_read(&self, id: &str, facts: ChannelFacts) -> laravel::Result<()> {
        self.authorize(
            "channel.read",
            Some((id, ResourceKind::Channel(facts))),
            Context::None,
        )
        .map_err(|_| not_found())
    }

    /// Adapt the engine result for an already-visible target. Preserve the
    /// stable denial code through Laravel's API error renderer.
    pub(super) fn authorize(
        &self,
        action: &str,
        resource: Option<(&str, ResourceKind)>,
        context: Context,
    ) -> laravel::Result<()> {
        let decision = self.decision(action, resource, context);
        if decision.effect == Effect::Allow {
            return Ok(());
        }
        Err(ApiError {
            status: StatusCode::FORBIDDEN,
            body: ErrorEnvelope::new(
                ErrorCode::AuthorizationReason(decision.reason_code.into()),
                decision.reason,
            ),
        }
        .into_laravel_error())
    }

    fn decision(
        &self,
        action: &str,
        resource: Option<(&str, ResourceKind)>,
        context: Context,
    ) -> opencompany_authz::Decision {
        let mut facts = self.facts.clone();
        if let Some((id, kind)) = resource {
            facts.resource = Some(Resource {
                id: id.into(),
                workspace_id: Some(self.scope.id().to_string()),
                kind,
            });
        }
        facts.context = context;
        decide(
            &Request {
                actor: Some(self.actor_id.into()),
                workspace: Some(self.scope.id().to_string()),
                on_behalf_of: self.on_behalf_of.map(str::to_owned),
                action: action.into(),
            },
            &facts,
        )
    }

    async fn channel_facts(&self, channel: &Channel) -> laravel::Result<ChannelFacts> {
        let channel_type = match ChannelKind::from_storage(&channel.r#type)? {
            ChannelKind::Public => ChannelType::Public,
            ChannelKind::Private => ChannelType::Private,
            ChannelKind::Dm => ChannelType::Dm,
            ChannelKind::External => ChannelType::External,
        };
        let members = chat::members(self.scope, &channel.id)
            .await?
            .into_iter()
            .map(|member| {
                let role = if member.role == "admin" {
                    RoleFacts::Admin
                } else {
                    RoleFacts::Member
                };
                (member.user_id, role)
            })
            .collect();
        Ok(ChannelFacts {
            channel_type,
            members,
        })
    }
}

/// Conceal malformed route identifiers before they reach a SQL text bind.
pub(super) fn require_id(id: &str) -> laravel::Result<()> {
    if super::valid_id(id) {
        Ok(())
    } else {
        Err(not_found())
    }
}

/// Render all invisible or missing chat resources consistently.
pub fn not_found() -> laravel::Error {
    ApiError {
        status: StatusCode::NOT_FOUND,
        body: ErrorEnvelope::new(ErrorCode::NotFound, "Not found."),
    }
    .into_laravel_error()
}

/// Report one validation error with its wire field name.
pub fn invalid(field: &'static str, message: impl Into<String>) -> laravel::Error {
    let mut invalid = InvalidInput::new();
    invalid.add(field, message.into());
    invalid.into()
}
