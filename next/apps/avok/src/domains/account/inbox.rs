//! Inbox event production and disclosure-safe resource assembly.

use std::collections::{BTreeMap, BTreeSet};

use laravel::str::Uuid;
use serde::Serialize;

use crate::{
    domains::events::{Actor, EventAudience, EventEnvelope, EventLog, EventRoute},
    models::{
        account::{self, NewNotification, Notification},
        workspace_scope::WorkspaceScope,
        workspaces,
    },
};

/// Display category shared by imported notifications and the SPA inbox.
#[derive(Clone, Copy)]
pub enum NoticeKind {
    Approval,
    Task,
    Message,
    Agent,
    System,
    Mention,
}

impl NoticeKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Task => "task",
            Self::Message => "message",
            Self::Agent => "agent",
            Self::System => "system",
            Self::Mention => "mention",
        }
    }
}

/// A notification from a trusted domain producer. The producer must check that
/// the recipient may see the underlying resource and any supplied link.
pub struct Notice<'a> {
    pub recipient: &'a str,
    pub actor: Actor,
    pub kind: NoticeKind,
    pub title: &'a str,
    pub message: &'a str,
    pub action_url: Option<&'a str>,
}

/// Public notification data shared by the API and recipient realtime topic.
#[derive(Serialize)]
pub(crate) struct InboxItem {
    id: String,
    workspace_id: Uuid,
    #[serde(rename = "type")]
    kind: String,
    title: String,
    message: String,
    is_read: bool,
    action_url: Option<String>,
    actor: Option<InboxActor>,
    created_at: Option<String>,
}

#[derive(Clone, Serialize)]
struct InboxActor {
    id: String,
    name: String,
    avatar: Option<String>,
}

/// Resolve actor details from current workspace participation in one query.
/// Imported rows whose actors have left the workspace remain readable.
pub(crate) async fn project(
    scope: &WorkspaceScope,
    rows: Vec<Notification>,
) -> laravel::Result<Vec<InboxItem>> {
    let ids: BTreeSet<_> = rows.iter().filter_map(|row| row.actor_id.clone()).collect();
    let actors: BTreeMap<_, _> =
        workspaces::participants(scope, &ids.into_iter().collect::<Vec<_>>())
            .await?
            .into_iter()
            .map(|actor| {
                (
                    actor.id.clone(),
                    InboxActor {
                        id: actor.id,
                        name: actor.name,
                        avatar: actor.avatar,
                    },
                )
            })
            .collect();
    Ok(rows
        .into_iter()
        .map(|row| {
            let actor = row.actor_id.as_ref().and_then(|id| actors.get(id)).cloned();
            InboxItem {
                id: row.id,
                workspace_id: row.workspace_id,
                kind: row.kind,
                title: row.title,
                message: row.message,
                is_read: row.is_read,
                action_url: row.action_url,
                actor,
                created_at: row.created_at.map(|timestamp| timestamp.to_string()),
            }
        })
        .collect())
}

/// Commit the inbox projection with its `notification.created` event.
/// A failed event append rolls back the projection, so the stream cannot
/// observe an item before the recipient can list it.
pub async fn publish(
    scope: &WorkspaceScope,
    log: &EventLog,
    notice: Notice<'_>,
) -> laravel::Result<String> {
    account::transaction(async || {
        // Check the recipient before persisting any private content.
        let recipient = workspaces::participant(scope, notice.recipient)
            .await?
            .filter(|recipient| recipient.kind == "human")
            .ok_or_else(|| laravel::abort(404))?;
        let actor_id = notice.actor.id.as_ref().map(|id| id.as_str());
        let row = account::insert_notification(
            scope,
            NewNotification {
                recipient: &recipient.id,
                actor: actor_id,
                kind: notice.kind.as_str(),
                title: notice.title,
                message: notice.message,
                action_url: notice.action_url,
            },
        )
        .await?;
        let id = row.id.clone();
        let item = project(scope, vec![row])
            .await?
            .pop()
            .ok_or_else(|| laravel::Error::msg("Notification projection returned no row."))?;
        let mut event = EventEnvelope::new(
            "notification.created".parse()?,
            "account".parse()?,
            notice.actor,
            EventAudience::Recipient {
                user_id: recipient.id.parse()?,
            },
        );
        event.subject = Some(id.clone());
        event.route = Some(EventRoute::Notification);
        event.public_payload = Some(serde_json::json!({"notification": item}));
        log.append_current(scope, event).await?;
        Ok(id)
    })
    .await
}
