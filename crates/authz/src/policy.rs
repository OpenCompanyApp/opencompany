//! Role capabilities, the action registry, tool classification and preset defaults.
//! The ordered tables also produce the legacy policy fingerprint.

use serde::{Serialize, Serializer, ser::SerializeMap};

use crate::{
    Effect, VERSION,
    facts::{ActorKind, MemberRole},
};

/// Effective human roles. Owner is derived from the workspace, never from a
/// stored membership row.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Owner,
    Admin,
    Approver,
    Member,
    Viewer,
}

impl Role {
    /// Returns the effective role for a stored membership value.
    pub const fn from_member(role: MemberRole) -> Option<Self> {
        match role {
            MemberRole::Admin => Some(Self::Admin),
            MemberRole::Approver => Some(Self::Approver),
            MemberRole::Member => Some(Self::Member),
            MemberRole::Viewer => Some(Self::Viewer),
            MemberRole::Unknown => None,
        }
    }

    /// Returns the stable role name used in audit explanations.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Approver => "approver",
            Self::Member => "member",
            Self::Viewer => "viewer",
        }
    }

    /// Whether this role carries workspace administrator authority.
    pub const fn is_admin(self) -> bool {
        matches!(self, Self::Owner | Self::Admin)
    }
}

/// A fixed capability that a human role may hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum Capability {
    #[serde(rename = "workspace.read")]
    WorkspaceRead,
    #[serde(rename = "workspace.write")]
    WorkspaceWrite,
    #[serde(rename = "channel.create")]
    ChannelCreate,
    #[serde(rename = "channel.moderate")]
    ChannelModerate,
    #[serde(rename = "agent.create")]
    AgentCreate,
    #[serde(rename = "agent.manage")]
    AgentManage,
    #[serde(rename = "agent.grants")]
    AgentGrants,
    #[serde(rename = "approval.resolve")]
    ApprovalResolve,
    #[serde(rename = "member.manage")]
    MemberManage,
    #[serde(rename = "settings.read")]
    SettingsRead,
    #[serde(rename = "settings.update")]
    SettingsUpdate,
    #[serde(rename = "settings.operate")]
    SettingsOperate,
    #[serde(rename = "settings.danger")]
    SettingsDanger,
    #[serde(rename = "ai_gateway.manage")]
    AiGatewayManage,
    #[serde(rename = "audit.read")]
    AuditRead,
    #[serde(rename = "policy.edit")]
    PolicyEdit,
}

impl Capability {
    /// Returns the stable capability name used in explanations and fingerprints.
    pub const fn as_str(self) -> &'static str {
        use Capability::*;
        match self {
            WorkspaceRead => "workspace.read",
            WorkspaceWrite => "workspace.write",
            ChannelCreate => "channel.create",
            ChannelModerate => "channel.moderate",
            AgentCreate => "agent.create",
            AgentManage => "agent.manage",
            AgentGrants => "agent.grants",
            ApprovalResolve => "approval.resolve",
            MemberManage => "member.manage",
            SettingsRead => "settings.read",
            SettingsUpdate => "settings.update",
            SettingsOperate => "settings.operate",
            SettingsDanger => "settings.danger",
            AiGatewayManage => "ai_gateway.manage",
            AuditRead => "audit.read",
            PolicyEdit => "policy.edit",
        }
    }
}

use Capability::*;

const MEMBER: [Capability; 4] = [WorkspaceRead, WorkspaceWrite, ChannelCreate, AgentCreate];
const ADMIN: [Capability; 15] = [
    WorkspaceRead,
    WorkspaceWrite,
    ChannelCreate,
    ChannelModerate,
    AgentCreate,
    AgentManage,
    AgentGrants,
    ApprovalResolve,
    MemberManage,
    SettingsRead,
    SettingsUpdate,
    SettingsOperate,
    AiGatewayManage,
    AuditRead,
    PolicyEdit,
];

const ROLES: &[(&str, &[Capability])] = &[
    ("owner", &append::<15, 16>(ADMIN, SettingsDanger)),
    ("admin", &ADMIN),
    ("approver", &append::<4, 5>(MEMBER, ApprovalResolve)),
    ("member", &MEMBER),
    ("viewer", &[WorkspaceRead]),
];

/// Concatenates the fixed role lists while preserving their fingerprint order.
const fn append<const N: usize, const M: usize>(
    base: [Capability; N],
    extra: Capability,
) -> [Capability; M] {
    let mut result = [extra; M];
    let mut i = 0;
    while i < N {
        result[i] = base[i];
        i += 1;
    }
    result
}

/// Reports whether the effective human role carries a capability.
pub fn has(role: Option<Role>, capability: Capability) -> bool {
    role.is_some_and(|role| {
        ROLES.iter().any(|(name, capabilities)| {
            *name == role.as_str() && capabilities.contains(&capability)
        })
    })
}

/// When to append an authorization decision to the ledger.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditMode {
    Always,
    Deny,
    Never,
}

impl AuditMode {
    /// Whether the app must persist this decision before performing the action.
    pub const fn records(self, effect: Effect) -> bool {
        match self {
            Self::Always => true,
            Self::Deny => !matches!(effect, Effect::Allow),
            Self::Never => false,
        }
    }
}

/// Routing and audit information shared by decision dispatch and policy_hash.
#[derive(Clone, Copy)]
pub(crate) struct Spec {
    pub rule: Rule,
    pub actors: &'static [ActorKind],
    pub audit: AuditMode,
}

impl Serialize for Spec {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(3))?;
        map.serialize_entry("rule", self.rule.legacy_name())?;
        map.serialize_entry("actors", self.actors)?;
        map.serialize_entry("audit", &self.audit)?;
        map.end()
    }
}

const HUMAN: &[ActorKind] = &[ActorKind::Human];
const AGENT: &[ActorKind] = &[ActorKind::Agent];
const BOTH: &[ActorKind] = &[ActorKind::Human, ActorKind::Agent];
const KEY: &[ActorKind] = &[ActorKind::ApiKey];
const COMMAND_PREFIX: &str = "settings.command.";

/// Rule dispatch for the fixed action registry.
#[derive(Clone, Copy)]
pub(crate) enum Rule {
    Capability(Capability),
    ChannelRead,
    ChannelPost,
    ChannelManageMembers,
    ChannelJoin,
    ChannelLeave,
    MessageOwned,
    DocumentRead,
    DocumentWrite,
    DocumentCreate,
    DocumentComment,
    DocumentCommentManage,
    AgentCreate,
    AgentManaged,
    AgentAdmin,
    AgentDelegate,
    ToolInvoke,
    ApprovalResolve,
    MemberChange,
    PlatformOperator,
    GatewayInvoke,
}

impl Rule {
    /// PHP method names are part of the persisted policy fingerprint.
    const fn legacy_name(self) -> &'static str {
        match self {
            Self::Capability(_) => "capabilityRule",
            Self::ChannelRead => "channelReadRule",
            Self::ChannelPost => "channelPostRule",
            Self::ChannelManageMembers => "channelManageMembersRule",
            Self::ChannelJoin => "channelJoinRule",
            Self::ChannelLeave => "channelLeaveRule",
            Self::MessageOwned => "messageOwnedRule",
            Self::DocumentRead => "documentReadRule",
            Self::DocumentWrite => "documentWriteRule",
            Self::DocumentCreate => "documentCreateRule",
            Self::DocumentComment => "documentCommentRule",
            Self::DocumentCommentManage => "documentCommentManageRule",
            Self::AgentCreate => "agentCreateRule",
            Self::AgentManaged => "agentManagedRule",
            Self::AgentAdmin => "agentAdminRule",
            Self::AgentDelegate => "agentDelegateRule",
            Self::ToolInvoke => "toolInvokeRule",
            Self::ApprovalResolve => "approvalResolveRule",
            Self::MemberChange => "memberChangeRule",
            Self::PlatformOperator => "platformOperatorRule",
            Self::GatewayInvoke => "gatewayInvokeRule",
        }
    }
}

const ACTIONS: &[(&str, Spec)] = &[
    (
        "workspace.read",
        Spec {
            rule: Rule::Capability(WorkspaceRead),
            actors: HUMAN,
            audit: AuditMode::Never,
        },
    ),
    (
        "workspace.write",
        Spec {
            rule: Rule::Capability(WorkspaceWrite),
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "audit.read",
        Spec {
            rule: Rule::Capability(AuditRead),
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "policy.edit",
        Spec {
            rule: Rule::Capability(PolicyEdit),
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "channel.create",
        Spec {
            rule: Rule::Capability(ChannelCreate),
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "channel.read",
        Spec {
            rule: Rule::ChannelRead,
            actors: BOTH,
            audit: AuditMode::Deny,
        },
    ),
    (
        "channel.post",
        Spec {
            rule: Rule::ChannelPost,
            actors: BOTH,
            audit: AuditMode::Deny,
        },
    ),
    (
        "channel.manage_members",
        Spec {
            rule: Rule::ChannelManageMembers,
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "channel.join",
        Spec {
            rule: Rule::ChannelJoin,
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "channel.leave",
        Spec {
            rule: Rule::ChannelLeave,
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "message.delete",
        Spec {
            rule: Rule::MessageOwned,
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "message.reaction.remove",
        Spec {
            rule: Rule::MessageOwned,
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "document.read",
        Spec {
            rule: Rule::DocumentRead,
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "document.write",
        Spec {
            rule: Rule::DocumentWrite,
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "document.delete",
        Spec {
            rule: Rule::DocumentWrite,
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "document.create",
        Spec {
            rule: Rule::DocumentCreate,
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "document.comment",
        Spec {
            rule: Rule::DocumentComment,
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "document.comment.manage",
        Spec {
            rule: Rule::DocumentCommentManage,
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "agent.read",
        Spec {
            rule: Rule::Capability(WorkspaceRead),
            actors: HUMAN,
            audit: AuditMode::Never,
        },
    ),
    (
        "agent.create",
        Spec {
            rule: Rule::AgentCreate,
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "agent.update",
        Spec {
            rule: Rule::AgentManaged,
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "agent.read_identity",
        Spec {
            rule: Rule::AgentManaged,
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "agent.update_identity",
        Spec {
            rule: Rule::AgentManaged,
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "agent.delete",
        Spec {
            rule: Rule::AgentManaged,
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "agent.reassign_manager",
        Spec {
            rule: Rule::AgentAdmin,
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "agent.update_grants",
        Spec {
            rule: Rule::AgentAdmin,
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "agent.delegate",
        Spec {
            rule: Rule::AgentDelegate,
            actors: AGENT,
            audit: AuditMode::Deny,
        },
    ),
    (
        "tool.invoke",
        Spec {
            rule: Rule::ToolInvoke,
            actors: AGENT,
            audit: AuditMode::Never,
        },
    ),
    (
        "approval.resolve",
        Spec {
            rule: Rule::ApprovalResolve,
            actors: BOTH,
            audit: AuditMode::Always,
        },
    ),
    (
        "member.invite",
        Spec {
            rule: Rule::Capability(MemberManage),
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "member.update_role",
        Spec {
            rule: Rule::MemberChange,
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "member.remove",
        Spec {
            rule: Rule::MemberChange,
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "settings.read",
        Spec {
            rule: Rule::Capability(SettingsRead),
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "settings.update",
        Spec {
            rule: Rule::Capability(SettingsUpdate),
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "settings.diagnostics.platform",
        Spec {
            rule: Rule::PlatformOperator,
            actors: HUMAN,
            audit: AuditMode::Deny,
        },
    ),
    (
        "ai_gateway.manage",
        Spec {
            rule: Rule::Capability(AiGatewayManage),
            actors: HUMAN,
            audit: AuditMode::Always,
        },
    ),
    (
        "ai_gateway.invoke",
        Spec {
            rule: Rule::GatewayInvoke,
            actors: KEY,
            audit: AuditMode::Deny,
        },
    ),
];

const SETTINGS_COMMANDS: &[(&str, Capability)] = &[
    ("pause_agents", SettingsOperate),
    ("resume_agents", SettingsOperate),
    ("reset_agents", SettingsOperate),
    ("retry_failed_jobs", SettingsOperate),
    ("flush_failed_jobs", SettingsOperate),
    ("refresh_mcp_tools", SettingsOperate),
    ("test_telegram", SettingsOperate),
    ("reindex_documents", SettingsOperate),
    ("clear_embedding_cache", SettingsOperate),
    ("reindex_documents_fresh", SettingsDanger),
    ("reset_embeddings", SettingsDanger),
    ("reset_memory", SettingsDanger),
    ("clear_conversation_summaries", SettingsDanger),
];

/// Returns the known action names, including individual settings commands.
pub fn actions() -> impl Iterator<Item = String> {
    ACTIONS.iter().map(|(name, _)| (*name).to_owned()).chain(
        SETTINGS_COMMANDS
            .iter()
            .map(|(name, _)| format!("{COMMAND_PREFIX}{name}")),
    )
}

/// Audit defaults to always for unknown actions.
pub fn audit_mode(action: &str) -> AuditMode {
    spec(action).map_or(AuditMode::Always, |spec| spec.audit)
}

/// Finds the action and all information needed for dispatch in the registry.
pub(crate) fn spec(action: &str) -> Option<Spec> {
    if let Some(command) = action.strip_prefix(COMMAND_PREFIX) {
        return SETTINGS_COMMANDS
            .iter()
            .find(|(name, _)| *name == command)
            .map(|(_, capability)| Spec {
                rule: Rule::Capability(*capability),
                actors: HUMAN,
                audit: AuditMode::Always,
            });
    }
    ACTIONS
        .iter()
        .find(|(name, _)| *name == action)
        .map(|(_, spec)| *spec)
}

/// Preset defaults do not confer workspace access or waive engine invariants.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Personal,
    Company,
    #[default]
    #[serde(other)]
    Team,
}

impl Preset {
    /// Stable preset name for the audit trace.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Team => "team",
            Self::Company => "company",
        }
    }
}

/// Action classes categorize reversibility and exposure for the tool gate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionClass {
    Read,
    ReversibleEdit,
    Delete,
    Purge,
    ExternalDraft,
    #[default]
    ExternalSend,
    Spend,
    ExposureWidening,
    Structural,
    Governance,
    Floor,
    #[serde(other)]
    Unknown,
}

use ActionClass::*;

const NO_ALWAYS_EXCEPTION: &[ActionClass] = &[Purge, ExposureWidening, Structural];

impl ActionClass {
    /// Returns the class name used by the policy wire format.
    pub const fn as_str(self) -> &'static str {
        match self {
            Read => "read",
            ReversibleEdit => "reversible_edit",
            Delete => "delete",
            Purge => "purge",
            ExternalDraft => "external_draft",
            ExternalSend => "external_send",
            Spend => "spend",
            ExposureWidening => "exposure_widening",
            Structural => "structural",
            Governance => "governance",
            Floor => "floor",
            Unknown => "unknown",
        }
    }

    /// Whether the effect stays internal and can be reverted.
    pub const fn is_reversible(self) -> bool {
        matches!(self, Read | ReversibleEdit | Delete | ExternalDraft)
    }

    /// Whether the operation leaves the workspace or widens its exposure.
    pub const fn is_external(self) -> bool {
        matches!(self, ExternalSend | Spend | ExposureWidening)
    }

    /// Whether the class may be covered by an open-ended grant.
    pub fn permits_always_exception(self) -> bool {
        !NO_ALWAYS_EXCEPTION.contains(&self)
    }
}

/// Default quorum for a gated action. Explicit grants and the hard floor
/// remain the responsibility of the policy engine.
pub struct ApprovalRequirement {
    pub count: i32,
    pub requires_admin: bool,
}

/// Resolve the preset defaults. For spend, the Company quorum applies
/// when trusted budget policy escalates the call for review.
pub const fn approval_requirement(class: ActionClass, preset: Preset) -> ApprovalRequirement {
    let count = match (class, preset) {
        (Floor | Read | ReversibleEdit | ExternalDraft, _)
        | (Delete, Preset::Personal | Preset::Team)
        | (Purge, Preset::Personal) => 0,
        (Purge | Spend | ExposureWidening, Preset::Company) => 2,
        _ => 1,
    };
    ApprovalRequirement {
        count,
        requires_admin: matches!(
            (class, preset),
            (ExposureWidening, Preset::Team | Preset::Company)
        ),
    }
}

/// Looks up only the preset's default. The engine first applies the floor,
/// permissions, principal intersection, trigger rule and applicable grants.
pub const fn preset_gate(class: ActionClass, preset: Preset) -> Effect {
    if matches!(class, Floor) {
        Effect::Deny
    } else if approval_requirement(class, preset).count == 0 {
        Effect::Allow
    } else {
        Effect::ApprovalRequired
    }
}

/// Trusted metadata from the app's tool registry. Remote MCP hints must
/// never be translated into these fields.
#[derive(Clone, Copy, Debug, Default)]
pub struct ToolMetadata {
    pub declared_class: Option<ActionClass>,
    pub read_only: bool,
}

/// Classifies tools using an explicit install-level floor and trusted metadata.
/// Install additions win even over an MCP slug or a declared class.
pub fn classify(tool: &str, metadata: ToolMetadata, install_floor: &[String]) -> ActionClass {
    if install_floor.iter().any(|entry| entry == tool) {
        return Floor;
    }
    // A server must never classify its own tool as read or reversible.
    if is_mcp(tool) {
        return ExternalSend;
    }
    if let Some(class) = metadata.declared_class {
        return class;
    }
    TOOL_CLASSES.iter().find(|(name, _)| *name == tool).map_or(
        if metadata.read_only {
            Read
        } else {
            ExternalSend
        },
        |(_, class)| *class,
    )
}

/// Recognizes the PHP MCP slug pattern without compiling a regex on each call.
fn is_mcp(tool: &str) -> bool {
    let Some(suffix) = tool.strip_prefix("mcp_") else {
        return false;
    };
    let suffix = suffix.strip_suffix('\n').unwrap_or(suffix).as_bytes();
    let server_len = suffix
        .iter()
        .take_while(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || **byte == b'_')
        .count();
    suffix.windows(2).enumerate().any(|(index, window)| {
        index > 0
            && index <= server_len
            && window == b"__"
            && suffix
                .get(index + 2..)
                .is_some_and(|name| !name.is_empty() && !name.contains(&b'\n'))
    })
}

// Built-in writes and control-flow tools. Registry metadata supplies other reads.
const TOOL_CLASSES: &[(&str, ActionClass)] = &[
    // Reversible internal edits (recorded per run; revertible).
    ("update_task", ReversibleEdit),
    ("add_task_step", ReversibleEdit),
    ("update_task_step", ReversibleEdit),
    ("set_task_status", ReversibleEdit),
    ("create_task_step", ReversibleEdit),
    ("save_memory", ReversibleEdit),
    ("edit_memory", ReversibleEdit),
    ("send_channel_message", ReversibleEdit),
    ("edit_message", ReversibleEdit),
    ("pin_message", ReversibleEdit),
    ("add_message_reaction", ReversibleEdit),
    ("remove_message_reaction", ReversibleEdit),
    ("create_document", ReversibleEdit),
    ("update_document", ReversibleEdit),
    ("add_document_comment", ReversibleEdit),
    ("resolve_document_comment", ReversibleEdit),
    ("restore_document_version", ReversibleEdit),
    ("write_file", ReversibleEdit),
    ("create_folder", ReversibleEdit),
    ("move_file", ReversibleEdit),
    ("copy_file", ReversibleEdit),
    ("add_table_row", ReversibleEdit),
    ("update_table_row", ReversibleEdit),
    ("bulk_add_table_rows", ReversibleEdit),
    ("create_table_view", ReversibleEdit),
    ("update_table_view", ReversibleEdit),
    ("create_calendar_event", ReversibleEdit),
    ("update_calendar_event", ReversibleEdit),
    ("update_calendar_attendee", ReversibleEdit),
    ("remove_calendar_attendee", ReversibleEdit),
    ("create_list_item", ReversibleEdit),
    ("update_list_item", ReversibleEdit),
    ("add_list_item_comment", ReversibleEdit),
    ("convert_list_item_to_task", ReversibleEdit),
    ("vfs_patch", ReversibleEdit),
    ("vfs_write", ReversibleEdit),
    ("vfs_mkdir", ReversibleEdit),
    ("vfs_cp", ReversibleEdit),
    ("vfs_mv", ReversibleEdit),
    ("render_svg", ReversibleEdit),
    ("run_routine", ReversibleEdit),
    ("contact_agent", ReversibleEdit),
    ("wait", Read),
    ("wait_for_approval", Read),
    ("code_exec", Read),
    ("test_mcp_server", Read),
    ("discover_mcp_tools", Read),
    // Delete = move to trash (soft delete, restorable for 30 days). Only
    // models with SoftDeletes belong here.
    ("delete_document", Delete),
    ("delete_table_row", Delete),
    ("bulk_delete_table_rows", Delete),
    ("delete_list_item", Delete),
    // VFS rm moves documents, files, rows and list items to their trash
    // (restorable; purge is never a VFS operation), so it is a delete.
    ("vfs_rm", Delete),
    // Hard deletes of records that have no trash yet are purges. Move a
    // tool to DELETE only once its model soft-deletes.
    // The delete_file domain tool still hard-deletes workspace files
    // (FileSystemService::deleteFile); VFS rm trashes them instead.
    ("delete_file", Purge),
    ("delete_document_comment", Purge),
    ("delete_table_view", Purge),
    ("delete_calendar_event", Purge),
    ("delete_list_item_comment", Purge),
    ("delete_message", Purge),
    ("forget_memory", Purge),
    ("delete_routine", Purge),
    // Structural: schema and container changes are proposals.
    ("create_table", Structural),
    ("update_table", Structural),
    ("delete_table", Structural),
    ("add_table_column", Structural),
    ("update_table_column", Structural),
    ("delete_table_column", Structural),
    ("reorder_table_columns", Structural),
    ("create_list_status", Structural),
    ("update_list_status", Structural),
    ("delete_list_status", Structural),
    ("create_item_template", Structural),
    ("update_item_template", Structural),
    ("delete_item_template", Structural),
    ("create_channel", Structural),
    ("create_routine", Structural),
    ("update_routine", Structural),
    // Governance: agents, identity, grants, membership.
    ("create_agent", Governance),
    ("update_agent", Governance),
    ("delete_agent", Governance),
    ("update_agent_identity_file", Governance),
    ("update_agent_tool_permissions", Governance),
    ("update_agent_channel_access", Governance),
    ("update_agent_folder_access", Governance),
    ("update_agent_file_folder_access", Governance),
    ("update_agent_integration_access", Governance),
    ("add_channel_member", Governance),
    ("remove_channel_member", Governance),
    // Exposure widening: new outside reach for the workspace.
    ("add_mcp_server", ExposureWidening),
    ("update_mcp_server", ExposureWidening),
    ("remove_mcp_server", Governance),
    ("setup_integration_webhook", ExposureWidening),
    ("join_external_channel", ExposureWidening),
    // Trusting an external identity as a workspace member removes
    // untrusted-content labels from everything it sends.
    ("link_external_user", ExposureWidening),
    // Acts on a third-party chat platform.
    ("leave_external_channel", ExternalSend),
];

/// Hashes the live policy tables in the PHP fingerprint's insertion order.
/// A fingerprint error must stop any ledger write that depends on it.
pub fn policy_hash() -> Result<String, serde_json::Error> {
    let bytes = serde_json::to_vec(&(
        VERSION,
        OrderedMap(ROLES),
        OrderedMap(ACTIONS),
        OrderedMap(SETTINGS_COMMANDS),
        NO_ALWAYS_EXCEPTION,
    ))?;
    Ok(crate::sha256_hex(&bytes))
}

/// Preserve PHP's insertion order without maintaining a second policy table.
struct OrderedMap<V: 'static>(&'static [(&'static str, V)]);

impl<V: Serialize> Serialize for OrderedMap<V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}
