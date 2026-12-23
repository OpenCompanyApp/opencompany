//! Typed snapshots assembled by trusted application code within one workspace.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::policy::{ActionClass, Preset};

/// Identifies the action and its effective identities. Unknown actions are
/// represented as strings so the engine can deny and audit them.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Request {
    pub workspace: Option<String>,
    pub actor: Option<String>,
    pub on_behalf_of: Option<String>,
    #[serde(default)]
    pub action: String,
}

/// Facts for one decision. The caller loads and scopes all facts, including
/// nested channel/document data, and supplies the instant used for expiry.
#[derive(Clone, Debug)]
pub struct Facts {
    pub now: Option<String>,
    pub workspace: Workspace,
    pub actors: BTreeMap<String, Actor>,
    pub resource: Option<Resource>,
    pub context: Context,
}

/// The active workspace and its preset. Owner authority derives from this ID.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Workspace {
    #[serde(default)]
    pub id: String,
    pub owner_id: Option<String>,
    #[serde(default)]
    pub preset: Preset,
}

/// A membership row may contain an unrecognized role. Such a row establishes
/// membership without conveying any capability.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum MemberRole {
    Admin,
    Approver,
    Member,
    Viewer,
    #[serde(other)]
    Unknown,
}

/// The kind of identity authenticated by the application.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    Human,
    Agent,
    ApiKey,
    Unknown,
}

impl ActorKind {
    /// Returns the stable actor kind used in the audit trace.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Agent => "agent",
            Self::ApiKey => "api_key",
            Self::Unknown => "unknown",
        }
    }
}

/// Workspace membership and the attributes relevant to each kind of principal.
/// API key facts contain scope and expiry metadata only.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Actor {
    Human(Human),
    Agent(Agent),
    ApiKey(ApiKey),
    #[serde(other)]
    Unknown,
}

impl Actor {
    /// Returns the actor kind independently of ownership and membership.
    pub const fn kind(&self) -> ActorKind {
        match self {
            Self::Human(_) => ActorKind::Human,
            Self::Agent(_) => ActorKind::Agent,
            Self::ApiKey(_) => ActorKind::ApiKey,
            Self::Unknown => ActorKind::Unknown,
        }
    }

    /// Returns a display name for audit explanations when one was loaded.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Human(human) => human.name.as_deref(),
            Self::Agent(agent) => agent.name.as_deref(),
            _ => None,
        }
    }
}

/// A human's workspace role and separately assigned install operator status.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Human {
    pub name: Option<String>,
    pub workspace_role: Option<MemberRole>,
    #[serde(default)]
    pub platform_operator: bool,
}

/// An agent's workspace, direct manager and explicit grants.
#[derive(Clone, Debug, Deserialize)]
pub struct Agent {
    pub name: Option<String>,
    /// A detached legacy agent has no workspace membership.
    pub workspace_id: Option<String>,
    pub manager_id: Option<String>,
    /// None means unrestricted by the list. An empty list grants no channels.
    pub channel_grants: Option<Vec<String>>,
    #[serde(default)]
    pub contact_rules: BTreeMap<String, PermissionRule>,
}

/// Metadata for an API key after credential authentication.
#[derive(Clone, Debug, Deserialize)]
pub struct ApiKey {
    pub workspace_id: String,
    #[serde(default)]
    pub revoked: bool,
    pub expires_at: Option<String>,
    #[serde(default)]
    pub scopes: KeyScopes,
}

/// Allowed gateway operations and models. A model wildcard matches any model.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct KeyScopes {
    #[serde(default)]
    pub actions: Vec<GatewayOperation>,
    #[serde(default)]
    pub models: Vec<String>,
}

/// The gateway operation a key is being asked to perform.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
pub enum GatewayOperation {
    #[serde(rename = "models.list")]
    ListModels,
    #[serde(rename = "chat.completions")]
    ChatCompletions,
    #[serde(rename = "embeddings")]
    Embeddings,
    #[default]
    #[serde(other)]
    Unknown,
}

impl GatewayOperation {
    /// Returns the gateway operation's wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ListModels => "models.list",
            Self::ChatCompletions => "chat.completions",
            Self::Embeddings => "embeddings",
            Self::Unknown => "",
        }
    }
}

/// An explicit policy verdict on a tool or delegation target.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Allow,
    Deny,
}

/// An administrator's decision, optionally requiring approval on each call.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct PermissionRule {
    pub permission: Permission,
    #[serde(default)]
    pub requires_approval: bool,
}

/// Workspace boundary facts and the resource-specific payload.
#[derive(Clone, Debug, Deserialize)]
pub struct Resource {
    pub id: String,
    /// Legacy approval rows may be missing their workspace.
    pub workspace_id: Option<String>,
    #[serde(flatten)]
    pub kind: ResourceKind,
}

/// The resource's policy-relevant relationships and attributes.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResourceKind {
    Workspace,
    Channel(Channel),
    Message(OwnedChannelItem),
    Reaction(OwnedChannelItem),
    Document(Document),
    DocumentComment {
        owner_id: Option<String>,
        document: Option<Document>,
    },
    Agent {
        manager_id: Option<String>,
    },
    Member {
        user_id: Option<String>,
        role: Option<MemberRole>,
    },
    Approval {
        requester_id: Option<String>,
    },
    AiModel,
    #[serde(other)]
    Unknown,
}

/// Membership of a message or reaction's containing channel.
#[derive(Clone, Debug, Deserialize)]
pub struct OwnedChannelItem {
    pub owner_id: Option<String>,
    pub channel: Option<Channel>,
}

/// A conversation's visibility and the principals with membership.
#[derive(Clone, Debug, Deserialize)]
pub struct Channel {
    #[serde(default)]
    pub channel_type: ChannelType,
    #[serde(default)]
    pub members: BTreeMap<String, ChannelRole>,
}

/// Visibility values from the channel store.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ChannelType {
    Public,
    #[default]
    Private,
    Dm,
    External,
    #[serde(other)]
    Unknown,
}

/// A channel admin may moderate readable non-DM channels.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ChannelRole {
    Admin,
    Member,
    #[serde(other)]
    Unknown,
}

/// A document's flags and sharing chain, nearest ancestor first after self.
#[derive(Clone, Debug, Deserialize)]
pub struct Document {
    #[serde(default)]
    pub is_folder: bool,
    /// The document holds an agent's identity or memory, or sits in a folder
    /// that does.
    #[serde(default)]
    pub is_system: bool,
    /// Managers of the agents a system document belongs to. A folder shared by
    /// several agents lists each of their managers.
    #[serde(default)]
    pub agent_managers: Vec<String>,
    pub author_id: Option<String>,
    #[serde(default)]
    pub chain: Vec<DocumentNode>,
}

/// Sharing restrictions on the document itself or one ancestor.
#[derive(Clone, Debug, Deserialize)]
pub struct DocumentNode {
    pub id: String,
    pub author_id: Option<String>,
    #[serde(default)]
    pub shares: BTreeMap<String, ShareRole>,
}

/// A document share grants either reading or editing.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ShareRole {
    Viewer,
    Editor,
}

/// Facts whose meaning depends on the requested action.
#[derive(Clone, Debug, Default)]
pub enum Context {
    #[default]
    None,
    Tool(ToolContext),
    /// Server-resolved folder grants for a governed agent tool or VFS command.
    /// This does not make the legacy human document actions agent API endpoints.
    DocumentRuntime {
        allowed_folders: Vec<String>,
        denied_folders: Vec<String>,
        /// The workspace folder agents may write to without a grant. The
        /// engine applies it only where the preset allows that default.
        shared_folder: Option<String>,
    },
    ChannelManageMembers {
        target_in_workspace: bool,
    },
    AgentCreate {
        manager_id: Option<String>,
    },
    MemberUpdateRole {
        role: Option<MemberRole>,
    },
    Gateway {
        operation: GatewayOperation,
    },
}

/// Resolved tool facts. Use the classifier with trusted registry metadata and
/// the install floor. The exemption flag is reserved for internal control flow.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ToolContext {
    pub action_class: ActionClass,
    pub explicit_permission: Option<PermissionRule>,
    pub approval_exempt: bool,
    pub trigger_started: bool,
    pub grant: Grant,
}

/// Exceptions that the app verified cover this exact call. Grant consumption
/// and matching to a recipient, run or tool are application responsibilities.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Grant {
    pub scoped: bool,
    pub always: bool,
}
