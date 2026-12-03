//! Governed creation and membership for channels and one-to-one DMs.

use laravel::time::Timestamp;
use opencompany_authz::facts::{Context, ResourceKind};

use crate::models::{
    chat::{self, Channel, ChannelKind, ChannelMember, ChannelRole},
    workspaces::participant,
};

use super::{ChatAccess, access::require_id, invalid, not_found, valid_id};

/// Validate creation input and make the acting principal the initial admin.
/// Private channels with several participants serve as group chats.
pub async fn create_channel(
    access: &ChatAccess<'_>,
    name: &str,
    kind: ChannelKind,
    description: Option<&str>,
    member_ids: &[String],
) -> laravel::Result<Channel> {
    access.authorize("channel.create", None, Context::None)?;
    if !valid_id(name) {
        return Err(invalid(
            "name",
            "Enter a channel name of at most 255 characters.",
        ));
    }
    if !matches!(kind, ChannelKind::Public | ChannelKind::Private) {
        return Err(invalid("type", "Choose public or private."));
    }
    if description.is_some_and(|text| text.contains('\0') || text.chars().count() > 10_000) {
        return Err(invalid("description", "Enter at most 10,000 characters."));
    }
    let members: std::collections::BTreeSet<_> = member_ids.iter().collect();
    if members.len() != member_ids.len()
        || members.len() > 100
        || members.iter().any(|id| !valid_id(id))
    {
        return Err(invalid(
            "member_ids",
            "Supply at most 100 distinct participant IDs.",
        ));
    }

    let scope = access.scope();
    chat::transaction(|| async {
        for member in &members {
            participant(scope, member).await?.ok_or_else(not_found)?;
        }
        let channel =
            chat::insert_channel(scope, name, kind, description, access.actor_id()).await?;
        chat::insert_member(scope, &channel.id, access.actor_id(), ChannelRole::Admin)
            .await?
            .ok_or_else(not_found)?;
        for member in members {
            if member != access.actor_id() {
                chat::insert_member(scope, &channel.id, member, ChannelRole::Member)
                    .await?
                    .ok_or_else(not_found)?;
            }
        }
        Ok(channel)
    })
    .await
}

/// Return the canonical private conversation for the authenticated subject and
/// a workspace participant. The workspace lock serializes pair creation even
/// when two users open the same pair simultaneously from opposite directions.
pub async fn open_direct(access: &ChatAccess<'_>, target: &str) -> laravel::Result<Channel> {
    access.authorize("workspace.write", None, Context::None)?;
    let subject = access.actor_id();
    if target == subject {
        return Err(invalid(
            "participant",
            "A direct message needs two different participants.",
        ));
    }
    require_id(target)?;
    let scope = access.scope();
    chat::transaction(|| async {
        participant(scope, target).await?.ok_or_else(not_found)?;
        chat::lock_dm_creation(scope).await?;
        if let Some(dm) = chat::direct_message(scope, subject, target).await? {
            let channel = chat::lock_channel(scope, &dm.channel_id)
                .await?
                .ok_or_else(not_found)?;
            if channel.r#type != ChannelKind::Dm.as_str() {
                return Err(not_found());
            }
            let members = chat::members(scope, &channel.id).await?;
            // Historical DM metadata can predate a participant's membership.
            // Repair only the stored pair with no evidence of a third party.
            if members
                .iter()
                .any(|member| member.user_id != subject && member.user_id != target)
                || chat::has_other_dm_authors(scope, &channel.id, subject, target).await?
            {
                return Err(not_found());
            }
            for id in [subject, target] {
                if !members.iter().any(|member| member.user_id == id) {
                    chat::insert_member(scope, &channel.id, id, ChannelRole::Member)
                        .await?
                        .ok_or_else(not_found)?;
                }
            }
            return access.readable_channel(&channel.id).await;
        }

        // Older channels may predate their pair row. Repair only the exact
        // pair with no historical message by another person.
        for channel in chat::channel_candidates(scope, Some(ChannelKind::Dm), None).await? {
            let channel_members = chat::members(scope, &channel.id).await?;
            if channel_members.len() == 2
                && channel_members
                    .iter()
                    .any(|member| member.user_id == subject)
                && channel_members
                    .iter()
                    .any(|member| member.user_id == target)
                && !chat::has_other_dm_authors(scope, &channel.id, subject, target).await?
            {
                access.readable_channel(&channel.id).await?;
                chat::insert_dm(scope, &channel.id, subject, target)
                    .await?
                    .ok_or_else(not_found)?;
                return Ok(channel);
            }
        }

        let channel = chat::insert_channel(scope, "DM", ChannelKind::Dm, None, subject).await?;
        for member in [subject, target] {
            chat::insert_member(scope, &channel.id, member, ChannelRole::Member)
                .await?
                .ok_or_else(not_found)?;
        }
        chat::insert_dm(scope, &channel.id, subject, target)
            .await?
            .ok_or_else(not_found)?;
        access.readable_channel(&channel.id).await
    })
    .await
}

/// Ensure membership using the engine's distinct public self-join and invite
/// rules. A repeated request returns the current membership.
pub async fn join_channel(
    access: &ChatAccess<'_>,
    channel_id: &str,
    target: &str,
) -> laravel::Result<ChannelMember> {
    require_id(target)?;
    let scope = access.scope();
    chat::transaction(|| async {
        let (_, facts) = access.lock_readable(channel_id).await?;
        let action = if target == access.actor_id() {
            "channel.join"
        } else {
            "channel.manage_members"
        };
        participant(scope, target).await?.ok_or_else(not_found)?;
        access.authorize(
            action,
            Some((channel_id, ResourceKind::Channel(facts))),
            Context::ChannelManageMembers {
                target_in_workspace: true,
            },
        )?;
        if let Some(member) = chat::membership(scope, channel_id, target).await? {
            return Ok(member);
        }
        chat::insert_member(scope, channel_id, target, ChannelRole::Member)
            .await?
            .ok_or_else(not_found)
    })
    .await
}

/// Remove a participant after applying leave or channel moderation policy.
pub async fn leave_channel(
    access: &ChatAccess<'_>,
    channel_id: &str,
    target: &str,
) -> laravel::Result<()> {
    require_id(target)?;
    let scope = access.scope();
    chat::transaction(|| async {
        let (_, facts) = access.lock_readable(channel_id).await?;
        let action = if target == access.actor_id() {
            "channel.leave"
        } else {
            "channel.manage_members"
        };
        participant(scope, target).await?.ok_or_else(not_found)?;
        access.authorize(
            action,
            Some((channel_id, ResourceKind::Channel(facts))),
            Context::ChannelManageMembers {
                target_in_workspace: true,
            },
        )?;
        if let Some(member) = chat::membership(scope, channel_id, target).await? {
            chat::drop_member(scope, member.id).await?;
        }
        Ok(())
    })
    .await
}

/// Mark a readable conversation as read for the caller's membership. The same
/// lock serializes this timestamp with new messages.
pub async fn mark_read(access: &ChatAccess<'_>, channel_id: &str) -> laravel::Result<()> {
    let scope = access.scope();
    chat::transaction(|| async {
        access.lock_readable(channel_id).await?;
        if let Some(member) = chat::membership(scope, channel_id, access.actor_id()).await? {
            chat::mark_read(scope, member.id, Timestamp::now()).await?;
        }
        Ok(())
    })
    .await
}

/// Count unread messages after resolving the channel and caller's membership.
pub async fn unread_count(access: &ChatAccess<'_>, channel_id: &str) -> laravel::Result<u64> {
    access.readable_channel(channel_id).await?;
    let scope = access.scope();
    if let Some(member) = chat::membership(scope, channel_id, access.actor_id()).await? {
        return chat::unread_count(scope, &member).await;
    }
    Ok(0)
}

/// Join the new agent to the conventional public channel, when present.
/// Caller provisions the agent and owns the transaction.
pub(crate) async fn join_general(
    scope: &crate::models::workspace_scope::WorkspaceScope,
    agent: &str,
) -> laravel::Result<()> {
    if let Some(channel) = chat::channel_candidates(scope, Some(ChannelKind::Public), None)
        .await?
        .into_iter()
        .find(|channel| channel.name == "general")
    {
        chat::insert_member(scope, &channel.id, agent, ChannelRole::Member).await?;
    }
    Ok(())
}
