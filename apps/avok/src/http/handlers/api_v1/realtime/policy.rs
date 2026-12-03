//! Revalidate the identity package's opening credential and delegate stream
//! decisions to the normal authorization engine and scoped facts readers.

use laravel::{http::StatusCode, str::Uuid};
use opencompany_authz::{
    Effect, Request,
    facts::{Resource, ResourceKind},
};
use opencompany_stream::{Id, Topic};

use crate::{
    domains::events::{AccessLoss, Decision, EventAudience, StreamAuthorization},
    http::auth::{AuthorizedWorkspace, Identity, Principal},
    models::{events, workspace_scope::WorkspaceScope},
};

/// Durable authenticator reference. Contains only identity metadata supplied
/// by the principal extractor. Any access check refreshes the original credential.
pub(super) struct ApiStreamAuthorization {
    pub(super) principal: Principal,
    pub(super) scope: WorkspaceScope,
}

impl ApiStreamAuthorization {
    /// Refresh the exact session/token and recompute base facts for the workspace.
    async fn workspace(&self) -> Result<(Principal, AuthorizedWorkspace), AccessLoss> {
        let principal = self
            .principal
            .refresh_credential()
            .await
            .map_err(access_loss)?;
        let workspace = AuthorizedWorkspace::read(&principal, self.scope.id())
            .await
            .map_err(access_loss)?;
        Ok((principal, workspace))
    }

    /// Resolve a current channel as a scoped resource and let the existing
    /// channel.read rule evaluate it with current workspace and actor facts.
    /// The workspace read already enforces the identity service's bearer scope.
    async fn channel(
        &self,
        principal: &Principal,
        workspace: &AuthorizedWorkspace,
        id: &str,
    ) -> Result<bool, AccessLoss> {
        let Some(channel) = events::channel(workspace.scope(), id, principal.id())
            .await
            .map_err(access_loss)?
        else {
            return Ok(false);
        };
        let mut facts = workspace.facts().clone();
        let workspace_id = self.scope.id().to_string();
        facts.resource = Some(Resource {
            id: id.into(),
            workspace_id: Some(workspace_id.clone()),
            kind: ResourceKind::Channel(channel),
        });
        let request = Request {
            actor: Some(principal.id().into()),
            workspace: Some(workspace_id),
            action: "channel.read".into(),
            ..Request::default()
        };
        Ok(opencompany_authz::decide(&request, &facts).effect == Effect::Allow)
    }

    /// Distinguish an unrestricted workspace record from an absent or concealed
    /// resource. Any governing channel is evaluated through the same engine.
    async fn target(
        &self,
        principal: &Principal,
        workspace: &AuthorizedWorkspace,
        governing_channel: Option<Option<String>>,
    ) -> Result<bool, AccessLoss> {
        match governing_channel {
            None => Ok(false),
            Some(None) => Ok(true),
            Some(Some(channel)) => self.channel(principal, workspace, &channel).await,
        }
    }
}

impl StreamAuthorization for ApiStreamAuthorization {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn same_credential(&self, other: &dyn StreamAuthorization) -> bool {
        other.as_any().downcast_ref::<Self>().is_some_and(|other| {
            self.scope == other.scope
                && self.principal.identity() == other.principal.identity()
                && self.principal.credential_binding() == other.principal.credential_binding()
        })
    }

    fn revalidate(&self) -> Decision<'_, ()> {
        Box::pin(async move { self.workspace().await.map(|_| ()) })
    }

    fn topic<'a>(&'a self, topic: &'a Topic) -> Decision<'a, bool> {
        Box::pin(async move {
            let (principal, workspace) = self.workspace().await?;
            match topic {
                Topic::ChatMessageCreated { channel_id }
                | Topic::ChatReplyStream { channel_id }
                | Topic::ChatTyping { channel_id } => {
                    self.channel(&principal, &workspace, channel_id.as_str())
                        .await
                }
                Topic::ApprovalUpdated {
                    approval_id: Some(id),
                } => {
                    use crate::domains::work::{WorkAccess, approvals};
                    let access = WorkAccess::new(&workspace, &principal);
                    match approvals::visible(&access, id.as_str()).await {
                        Ok(_) => Ok(true),
                        Err(error)
                            if matches!(
                                error.status(),
                                StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
                            ) =>
                        {
                            Ok(false)
                        }
                        Err(error) => Err(access_loss(error)),
                    }
                }
                Topic::TaskUpdated { task_id: Some(id) } | Topic::RunUpdated { run_id: id } => {
                    let Some(key) = parse_uuid(id) else {
                        return Ok(false);
                    };
                    let channel = if matches!(topic, Topic::RunUpdated { .. }) {
                        events::run_channel(workspace.scope(), key).await
                    } else {
                        events::task_channel(workspace.scope(), key).await
                    }
                    .map_err(access_loss)?;
                    self.target(&principal, &workspace, channel).await
                }
                // A missing domain policy must never become workspace-wide read access.
                Topic::ChangeSetUpdated { .. } | Topic::ComputerFrame { .. } => Ok(false),
                Topic::NotificationCreated => {
                    Ok(matches!(principal.identity(), Identity::Human(_)))
                }
                _ => Ok(true),
            }
        })
    }

    fn audience<'a>(&'a self, audience: &'a EventAudience) -> Decision<'a, bool> {
        Box::pin(async move {
            let (principal, workspace) = self.workspace().await?;
            match audience {
                EventAudience::Workspace => Ok(true),
                EventAudience::Channel { channel_id } => {
                    self.channel(&principal, &workspace, channel_id.as_str())
                        .await
                }
                EventAudience::Recipient { user_id } => Ok(
                    matches!(principal.identity(), Identity::Human(id) if id == user_id.as_str()),
                ),
                EventAudience::Space { .. } | EventAudience::Internal => Ok(false),
            }
        })
    }
}

/// Map credential or workspace loss without exposing an engine or database error.
pub(super) fn access_loss(error: laravel::Error) -> AccessLoss {
    match error.status() {
        StatusCode::UNAUTHORIZED => AccessLoss::Unauthenticated,
        StatusCode::NOT_FOUND | StatusCode::FORBIDDEN => AccessLoss::Forbidden,
        _ => AccessLoss::Unavailable,
    }
}

fn parse_uuid(id: &Id) -> Option<Uuid> {
    Uuid::parse_str(id.as_str()).ok()
}
