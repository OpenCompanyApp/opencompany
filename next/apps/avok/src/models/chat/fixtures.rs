//! Workspace-scoped persistence for the PHP ChatSeeder browser contract.

use laravel::time::{Span, Timestamp};

use super::{Channel, ChannelKind, ChannelRole, Message, insert_member, membership};
use crate::models::{
    runtime::RuntimeApproval,
    workspace_scope::{ScopedChanges, WorkspaceScope},
};

const LOBBY: &str = "chat-e2e-lobby";
const ARCHIVE: &str = "chat-e2e-archive";

/// Seed stable, bookmarkable chat history and separate approvals for the
/// two Playwright projects. The testing CLI supplies the authorized workspace
/// and fixture participants. Reruns preserve records that tests have edited.
pub(crate) async fn seed_browser_history(
    scope: &WorkspaceScope,
    owner: &str,
    peer: &str,
    agent: &str,
) -> laravel::Result<()> {
    let start: Timestamp = "2026-01-01T00:00:00Z".parse()?;
    let welcome: Timestamp = "2026-01-02T00:00:00Z".parse()?;
    scope
        .serialize(async || {
            seed_channel(scope, LOBBY, "chat-lobby", owner, welcome).await?;
            seed_channel(
                scope,
                ARCHIVE,
                "chat-archive",
                owner,
                start + Span::new().seconds(50),
            )
            .await?;
            seed_message(
                scope,
                LOBBY,
                "chat-e2e-welcome".into(),
                peer,
                "Welcome to the chat lobby.",
                welcome,
            )
            .await?;

            // The oldest match must be outside the first 50-message history page.
            for offset in 0..=50 {
                let content = if offset == 0 {
                    "Original archive kickoff".into()
                } else {
                    format!("Archive follow-up {offset}")
                };
                seed_message(
                    scope,
                    ARCHIVE,
                    format!("chat-e2e-archive-{offset}"),
                    peer,
                    &content,
                    start + Span::new().seconds(offset),
                )
                .await?;
            }

            for (id, theme) in [
                ("385d2380-8389-40ad-adfe-12ffeaecb478", "light"),
                ("febe9cc2-8095-40e6-a159-1ccb4ded1f3a", "dark"),
            ] {
                if scope
                    .find::<RuntimeApproval>(id.to_owned())
                    .await?
                    .is_none()
                {
                    WorkspaceScope::create(
                        scope,
                        id.to_owned(),
                        (),
                        ScopedChanges::default()
                            .set(RuntimeApproval::kind, "action")?
                            .set(
                                RuntimeApproval::title,
                                format!("Review chat request ({theme})"),
                            )?
                            .set(
                                RuntimeApproval::description,
                                "Review the next step from this conversation.",
                            )?
                            .set(RuntimeApproval::status, "pending")?
                            .set(RuntimeApproval::requester_id, agent)?
                            .set(RuntimeApproval::channel_id, LOBBY)?
                            .set(RuntimeApproval::created_at, welcome)?,
                    )
                    .await?;
                }
            }
            Ok(())
        })
        .await
}

/// Keep the same channel URL on every run and ensure the fixture owner is
/// its admin. The parent must belong to this workspace before adding a member.
async fn seed_channel(
    scope: &WorkspaceScope,
    id: &str,
    name: &str,
    owner: &str,
    latest: Timestamp,
) -> laravel::Result<()> {
    if scope.find::<Channel>(id.to_owned()).await?.is_none() {
        WorkspaceScope::create(
            scope,
            id.to_owned(),
            (),
            ScopedChanges::default()
                .set(Channel::name, name)?
                .set(Channel::r#type, ChannelKind::Public.as_str())?
                .set(Channel::creator_id, owner)?
                .set(Channel::created_at, latest)?
                .set(Channel::updated_at, latest)?
                .set(Channel::last_message_at, latest)?,
        )
        .await?;
    }
    if membership(scope, id, owner).await?.is_none() {
        insert_member(scope, id, owner, ChannelRole::Admin).await?;
    }
    Ok(())
}

/// Preserve exact message keys, including the archive search target. The
/// message's composite foreign key enforces the owning channel and workspace.
async fn seed_message(
    scope: &WorkspaceScope,
    channel: &str,
    id: String,
    author: &str,
    content: &str,
    at: Timestamp,
) -> laravel::Result<()> {
    if scope.find::<Message>(id.clone()).await?.is_none() {
        WorkspaceScope::create(
            scope,
            id,
            (),
            ScopedChanges::default()
                .set(Message::channel_id, channel)?
                .set(Message::author_id, author)?
                .set(Message::content, content)?
                .set(Message::timestamp, at)?
                .set(Message::created_at, at)?,
        )
        .await?;
    }
    Ok(())
}
