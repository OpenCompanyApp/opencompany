//! Ownership declarations for workspace events and their current cursor state.

use laravel::{
    model::{Column, model},
    str::Uuid,
};

use super::workspace_scope::{Direct, ScopedModel, WorkspaceOwned};

/// Identity and position of an immutable event, owned directly by its workspace.
#[model(table = "workspace_events")]
pub struct WorkspaceEvent {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub position: i64,
}

impl ScopedModel for WorkspaceEvent {
    type Owner = Direct;
}

impl WorkspaceOwned for WorkspaceEvent {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// The transactional high-water mark and retention floor of one workspace.
#[model(table = "workspace_event_logs")]
pub struct WorkspaceEventLog {
    #[key]
    pub workspace_id: Uuid,
    pub namespace: Uuid,
    pub position: i64,
    pub retention_floor: i64,
}

impl ScopedModel for WorkspaceEventLog {
    type Owner = Direct;
}

impl WorkspaceOwned for WorkspaceEventLog {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}
/// Retired namespace history. A matching namespace from another workspace is
/// concealed by the same direct ownership rule as the active log.
#[model(table = "workspace_event_retired_namespaces")]
struct RetiredNamespace {
    #[key]
    namespace: Uuid,
    workspace_id: Uuid,
}

impl ScopedModel for RetiredNamespace {
    type Owner = Direct;
}

impl WorkspaceOwned for RetiredNamespace {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Check if the cursor namespace belongs to this workspace's retired history.
pub(crate) async fn retired_namespace(
    scope: &WorkspaceScope,
    namespace: Uuid,
) -> laravel::Result<bool> {
    Ok(scope.find::<RetiredNamespace>(namespace).await?.is_some())
}

// A narrow facts projection for the authorization engine. The scope predicate
// is attached before relationship connections are loaded.
use opencompany_authz::facts::{Channel, ChannelRole, ChannelType};
use std::collections::BTreeMap;

use super::workspace_scope::{OwnedThrough, Through, WorkspaceScope};

#[model(table = "channels")]
struct StreamChannel {
    id: String,
    workspace_id: Uuid,
    #[column("type")]
    kind: String,
}

impl ScopedModel for StreamChannel {
    type Owner = Direct;
}
impl WorkspaceOwned for StreamChannel {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

#[model(table = "channel_members")]
struct StreamChannelMember {
    id: Uuid,
    channel_id: String,
    user_id: String,
    role: String,
}

impl ScopedModel for StreamChannelMember {
    type Owner = Through<StreamChannel>;
}
impl OwnedThrough<StreamChannel> for StreamChannelMember {
    const PARENT_KEY: Column<Self, String> = Self::channel_id;
}

/// The selected channel and the current subscriber's membership facts.
pub(crate) async fn channel(
    scope: &WorkspaceScope,
    channel_id: &str,
    actor_id: &str,
) -> laravel::Result<Option<Channel>> {
    let Some(row) = scope.find::<StreamChannel>(channel_id.to_owned()).await? else {
        return Ok(None);
    };
    let member = scope
        .query::<StreamChannelMember>()
        .filter(StreamChannelMember::channel_id.eq(channel_id))
        .filter(StreamChannelMember::user_id.eq(actor_id))
        .first()
        .await?;
    let role = member.map(|member| match member.role.as_str() {
        "admin" => ChannelRole::Admin,
        "member" => ChannelRole::Member,
        _ => ChannelRole::Unknown,
    });
    let channel_type = match row.kind.as_str() {
        "public" => ChannelType::Public,
        "private" => ChannelType::Private,
        "dm" => ChannelType::Dm,
        "external" => ChannelType::External,
        _ => ChannelType::Unknown,
    };
    Ok(Some(Channel {
        channel_type,
        members: role.map_or_else(BTreeMap::new, |role| {
            BTreeMap::from([(actor_id.to_owned(), role)])
        }),
    }))
}

// The PHP API scopes these records to their workspace. If they have a
// governing channel, realtime also evaluates current channel policy.
macro_rules! routed_subjects {
    ($($model:ident, $get:ident, $table:literal, $key:ty);+ $(;)?) => {
        $(
            #[model(table = $table)]
            struct $model {
                id: $key,
                workspace_id: Uuid,
                channel_id: Option<String>,
            }

            impl ScopedModel for $model { type Owner = Direct; }
            impl WorkspaceOwned for $model {
                const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
            }

            pub(crate) async fn $get(scope: &WorkspaceScope, id: $key) -> laravel::Result<Option<Option<String>>> {
                Ok(scope.find::<$model>(id).await?.map(|row| row.channel_id))
            }
        )+
    };
}

routed_subjects!(
    StreamTask, task_channel, "tasks", Uuid;
    StreamApproval, approval_channel, "approval_requests", String;
    StreamRun, run_channel, "agent_runs", Uuid;
);
