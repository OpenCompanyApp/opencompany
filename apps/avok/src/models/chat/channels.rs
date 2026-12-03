//! Channel, membership and canonical two-party DM persistence.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

use crate::models::workspace_scope::{
    Direct, OwnedThrough, ScopedChanges, ScopedModel, Through, WorkspaceOwned, WorkspaceScope,
};

/// Conversation kinds stored in the PHP-compatible channel table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChannelKind {
    Public,
    Private,
    Dm,
    External,
}

impl ChannelKind {
    /// Decode without defaulting an unknown kind to public.
    pub fn from_storage(kind: &str) -> laravel::Result<Self> {
        match kind {
            "public" => Ok(Self::Public),
            "private" => Ok(Self::Private),
            "dm" => Ok(Self::Dm),
            "external" => Ok(Self::External),
            _ => Err(laravel::Error::msg("Unknown conversation kind.")),
        }
    }

    /// The stable database and API discriminator.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
            Self::Dm => "dm",
            Self::External => "external",
        }
    }
}

/// A conversation directly owned by its workspace.
#[model(table = "channels")]
pub struct Channel {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
    pub r#type: String,
    pub description: Option<String>,
    pub creator_id: Option<String>,
    pub external_provider: Option<String>,
    pub last_message_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for Channel {
    type Owner = Direct;
}

impl WorkspaceOwned for Channel {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// The information needed for policy facts and read state.
#[model(table = "channel_members")]
pub struct ChannelMember {
    pub id: Uuid,
    pub channel_id: String,
    pub user_id: String,
    pub role: String,
    pub joined_at: Option<Timestamp>,
    pub last_read_at: Option<Timestamp>,
    pub unread_count: i32,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for ChannelMember {
    type Owner = Through<Channel>;
}

impl OwnedThrough<Channel> for ChannelMember {
    const PARENT_KEY: Column<Self, String> = Self::channel_id;
}

/// A channel role assigned after the domain checks the membership policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChannelRole {
    Admin,
    Member,
}

/// Pair identity is scoped through the channel, including older rows that
/// predate the optional denormalized workspace key.
#[model(table = "direct_messages")]
pub struct DirectMessage {
    pub id: String,
    pub channel_id: String,
    pub workspace_id: Option<Uuid>,
    pub participant_key: Option<String>,
    pub user1_id: String,
    pub user2_id: String,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for DirectMessage {
    type Owner = Through<Channel>;
}

impl OwnedThrough<Channel> for DirectMessage {
    const PARENT_KEY: Column<Self, String> = Self::channel_id;
}

/// Fetch a workspace-scoped conversation for the domain policy check.
pub async fn channel(scope: &WorkspaceScope, id: &str) -> laravel::Result<Option<Channel>> {
    scope.find(id.to_owned()).await
}

/// Load candidate channels in stable order. Resource visibility must be applied
/// before paginating or returning any of these rows.
pub async fn channel_candidates(
    scope: &WorkspaceScope,
    kind: Option<ChannelKind>,
    provider: Option<&str>,
) -> laravel::Result<Vec<Channel>> {
    let mut query = scope.query::<Channel>();
    if let Some(kind) = kind {
        query = query.filter(Channel::r#type.eq(kind.as_str()));
    }
    if let Some(provider) = provider {
        query = query.filter(Channel::external_provider.eq(provider));
    }
    query.order_by(Channel::id.asc()).get().await
}

/// Insert a channel. The domain owns the initial membership transaction.
pub async fn insert_channel(
    scope: &WorkspaceScope,
    name: &str,
    kind: ChannelKind,
    description: Option<&str>,
    creator: &str,
) -> laravel::Result<Channel> {
    let now = Timestamp::now();
    WorkspaceScope::create(
        scope,
        Uuid::new_v4().to_string(),
        (),
        ScopedChanges::default()
            .set(Channel::name, name)?
            .set(Channel::r#type, kind.as_str())?
            .set(Channel::description, description.map(str::to_owned))?
            .set(Channel::creator_id, creator)?
            .set(Channel::created_at, now)?
            .set(Channel::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Channel insert did not return a row."))
}

/// Record activity after a successful post in the same transaction.
pub async fn touch_channel(
    scope: &WorkspaceScope,
    id: &str,
    now: Timestamp,
) -> laravel::Result<u64> {
    WorkspaceScope::update(
        scope,
        id.to_owned(),
        ScopedChanges::default().set(Channel::last_message_at, now)?,
    )
    .await
}

/// Load memberships for an authorized policy check or resource projection.
pub async fn members(
    scope: &WorkspaceScope,
    channel_id: &str,
) -> laravel::Result<Vec<ChannelMember>> {
    scope
        .query::<ChannelMember>()
        .filter(ChannelMember::channel_id.eq(channel_id))
        .order_by(ChannelMember::user_id.asc())
        .get()
        .await
}

/// Resolve a member by participant within the conversation.
pub async fn membership(
    scope: &WorkspaceScope,
    channel_id: &str,
    user_id: &str,
) -> laravel::Result<Option<ChannelMember>> {
    scope
        .query::<ChannelMember>()
        .filter(ChannelMember::channel_id.eq(channel_id) & ChannelMember::user_id.eq(user_id))
        .first()
        .await
}

/// Create a membership under the owning channel. The caller validates workspace
/// participation and holds the channel lock when checking for existing rows.
pub async fn insert_member(
    scope: &WorkspaceScope,
    channel_id: &str,
    user_id: &str,
    role: ChannelRole,
) -> laravel::Result<Option<ChannelMember>> {
    let now = Timestamp::now();
    WorkspaceScope::create(
        scope,
        Uuid::new_v4(),
        channel_id.to_owned(),
        ScopedChanges::default()
            .set(ChannelMember::user_id, user_id)?
            .set(
                ChannelMember::role,
                match role {
                    ChannelRole::Admin => "admin",
                    ChannelRole::Member => "member",
                },
            )?
            .set(ChannelMember::joined_at, now)?
            .set(ChannelMember::created_at, now)?
            .set(ChannelMember::updated_at, now)?,
    )
    .await
}

/// Remove a scoped membership by its stable key after authorization.
pub async fn drop_member(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<u64> {
    WorkspaceScope::delete::<ChannelMember>(scope, id).await
}

/// Store the read boundary for an existing membership. Posts and markers use
/// the channel lock so a concurrent commit can't fall behind this marker.
pub async fn mark_read(scope: &WorkspaceScope, id: Uuid, now: Timestamp) -> laravel::Result<u64> {
    WorkspaceScope::update(
        scope,
        id,
        ScopedChanges::default()
            .set(ChannelMember::last_read_at, now)?
            .set(ChannelMember::unread_count, 0_i32)?,
    )
    .await
}

/// Look up the two-party DM in either order. The pair columns also cover
/// imported rows whose derived participant key was absent.
pub async fn direct_message(
    scope: &WorkspaceScope,
    first: &str,
    second: &str,
) -> laravel::Result<Option<DirectMessage>> {
    let [a, b] = sorted_pair(first, second);
    let query = scope.query::<DirectMessage>();
    if let Some(existing) = query
        .filter(
            DirectMessage::participant_key.eq(format!("{a}:{b}"))
                & ((DirectMessage::user1_id.eq(a) & DirectMessage::user2_id.eq(b))
                    | (DirectMessage::user1_id.eq(b) & DirectMessage::user2_id.eq(a))),
        )
        .first()
        .await?
    {
        return Ok(Some(existing));
    }
    scope
        .query::<DirectMessage>()
        .filter(
            (DirectMessage::user1_id.eq(a) & DirectMessage::user2_id.eq(b))
                | (DirectMessage::user1_id.eq(b) & DirectMessage::user2_id.eq(a)),
        )
        .order_by(DirectMessage::id.asc())
        .first()
        .await
}

/// Persist pair identity alongside the channel and both memberships. A workspace
/// unique constraint arbitrates concurrent requests creating the same pair.
pub async fn insert_dm(
    scope: &WorkspaceScope,
    channel_id: &str,
    first: &str,
    second: &str,
) -> laravel::Result<Option<DirectMessage>> {
    let [a, b] = sorted_pair(first, second);
    let now = Timestamp::now();
    WorkspaceScope::create(
        scope,
        Uuid::new_v4().to_string(),
        channel_id.to_owned(),
        ScopedChanges::default()
            .set(DirectMessage::workspace_id, scope.id())?
            .set(DirectMessage::participant_key, format!("{a}:{b}"))?
            .set(DirectMessage::user1_id, a)?
            .set(DirectMessage::user2_id, b)?
            .set(DirectMessage::created_at, now)?
            .set(DirectMessage::updated_at, now)?,
    )
    .await
}

fn sorted_pair<'a>(a: &'a str, b: &'a str) -> [&'a str; 2] {
    if a <= b { [a, b] } else { [b, a] }
}

/// Remove direct-pair indexes before deleting an agent. The channels and
/// message history keep their normal retention lifecycle.
pub(crate) async fn remove_direct_pairs(
    scope: &WorkspaceScope,
    agent: &str,
) -> laravel::Result<()> {
    let matches = scope
        .query::<DirectMessage>()
        .filter(DirectMessage::user1_id.eq(agent) | DirectMessage::user2_id.eq(agent))
        .get()
        .await?;
    for pair in matches {
        WorkspaceScope::delete::<DirectMessage>(scope, pair.id).await?;
    }
    Ok(())
}
