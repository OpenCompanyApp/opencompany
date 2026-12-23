//! Resource rules for channels, their contents, and document sharing.

use super::{Check, Evaluation, RuleResult, allow, deny, mismatch};
use crate::{
    facts::{
        Actor, Channel, ChannelRole, ChannelType, Context, Document, Resource, ResourceKind,
        ShareRole,
    },
    policy::{Capability::*, Preset, Role, Rule},
};

impl Evaluation<'_> {
    /// Applies visibility before joinability or moderation, so private
    /// conversations never leak through a more specific denial.
    pub(super) fn channel_rule(&self, rule: Rule, trace: &mut Vec<String>) -> RuleResult {
        let Some(Resource {
            id,
            kind: ResourceKind::Channel(channel),
            ..
        }) = &self.facts.resource
        else {
            return Err(mismatch("This action needs a channel."));
        };

        if matches!(rule, Rule::ChannelManageMembers | Rule::ChannelLeave)
            && channel.channel_type == ChannelType::Dm
        {
            return Err(deny(
                "dm_membership_fixed",
                "Direct message participants cannot be changed.",
            ));
        }
        if matches!(rule, Rule::ChannelLeave) {
            return if channel.members.contains_key(self.id) {
                Ok(allow("channel_member", "Members may leave a channel."))
            } else {
                Err(deny(
                    "channel_not_member",
                    "The actor is not a member of this channel.",
                ))
            };
        }

        self.channel_readable(channel, id, trace)?;
        match rule {
            Rule::ChannelRead => Ok(allow(
                "channel_readable",
                "The actor can read this channel.",
            )),
            Rule::ChannelPost => {
                // Agent writes have a separate tool gate, enforced by the caller.
                if matches!(self.actor, Actor::Human(_)) {
                    self.require(WorkspaceWrite, trace)?;
                }
                Ok(allow(
                    "channel_postable",
                    "The actor can post in this channel.",
                ))
            }
            Rule::ChannelJoin => {
                if channel.channel_type != ChannelType::Public {
                    return Err(deny(
                        "channel_not_joinable",
                        "Only public channels can be joined without an invitation.",
                    ));
                }
                self.require(WorkspaceWrite, trace)?;
                Ok(allow(
                    "channel_joinable",
                    "Public channels are open to workspace members.",
                ))
            }
            Rule::ChannelManageMembers => {
                self.require(WorkspaceWrite, trace)?;
                if !matches!(
                    self.facts.context,
                    Context::ChannelManageMembers {
                        target_in_workspace: true
                    }
                ) {
                    return Err(deny(
                        "target_not_in_workspace",
                        "The user to add is not a member or agent of this workspace.",
                    ));
                }
                if !self.channel_moderator(channel) {
                    return Err(deny(
                        "channel_admin_required",
                        "Only a channel admin or a workspace admin can change channel members.",
                    ));
                }
                Ok(allow(
                    "channel_admin",
                    "The actor administers this channel.",
                ))
            }
            _ => Err(deny("unknown_action", "This is not a channel action.")),
        }
    }

    /// The point check mirrored by the application's readable-channel scope.
    /// An unrestricted agent grant list conveys no private/DM membership.
    fn channel_readable(&self, channel: &Channel, id: &str, trace: &mut Vec<String>) -> Check {
        let is_member = channel.members.contains_key(self.id);
        let kind = channel.channel_type;
        if let Actor::Agent(agent) = self.actor {
            let grants = agent.channel_grants.as_deref();
            let granted = grants.is_some_and(|ids| ids.iter().any(|grant| grant == id));
            if kind == ChannelType::Dm && !is_member && !granted {
                return Err(deny(
                    "channel_not_member",
                    "Agents read only the direct messages they take part in.",
                ));
            }
            if grants.is_some() && !granted {
                return Err(deny(
                    "agent_channel_not_granted",
                    "This agent's channel grants do not include this channel.",
                ));
            }
            if kind == ChannelType::Private && !is_member && !granted {
                return Err(deny(
                    "channel_not_member",
                    "Private channels are readable by their members only.",
                ));
            }
        } else {
            self.require(WorkspaceRead, trace)?;
            if kind != ChannelType::Public && !is_member {
                if kind == ChannelType::External && self.role.is_some_and(Role::is_admin) {
                    trace.push("channel:external_admin".into());
                    return Ok(());
                }
                return Err(deny(
                    "channel_not_member",
                    "This conversation is readable by its members only.",
                ));
            }
        }
        trace.push("channel:readable".into());
        Ok(())
    }

    fn channel_moderator(&self, channel: &Channel) -> bool {
        channel.members.get(self.id) == Some(&ChannelRole::Admin) || self.has(ChannelModerate)
    }

    /// Owners may remove their own items in readable channels. Moderators
    /// may remove others' items in readable non-DM channels.
    pub(super) fn message_owned(&self, trace: &mut Vec<String>) -> RuleResult {
        let is_message = self.request.action == "message.delete";
        let kind = if is_message { "message" } else { "reaction" };
        let item = match (is_message, self.resource_kind()) {
            (true, Some(ResourceKind::Message(item)))
            | (false, Some(ResourceKind::Reaction(item))) => Some(item),
            _ => None,
        };
        let (item, channel) = item
            .and_then(|item| item.channel.as_ref().map(|channel| (item, channel)))
            .ok_or_else(|| {
                deny(
                    "resource_type_mismatch",
                    format!("This action needs a {kind} with its channel."),
                )
            })?;
        // These rules are human-only, so the channel ID is irrelevant to the
        // human visibility check. The facts loader owns parent workspace scope.
        self.channel_readable(channel, "", trace)?;
        self.require(WorkspaceWrite, trace)?;
        if item.owner_id.as_deref() == Some(self.id) {
            let code = if is_message {
                "message_owner"
            } else {
                "reaction_owner"
            };
            return Ok(allow(code, format!("The actor owns this {kind}.")));
        }
        if channel.channel_type != ChannelType::Dm && self.channel_moderator(channel) {
            return Ok(allow(
                "channel_moderator",
                format!("A channel moderator may remove another member's {kind}."),
            ));
        }
        let code = if is_message {
            "message_owner_required"
        } else {
            "reaction_owner_required"
        };
        Err(deny(
            code,
            format!("Only the author (or a channel moderator outside DMs) may remove this {kind}."),
        ))
    }

    /// Retains the ordering of capability and share checks for each
    /// document action, including root creation and comment ownership.
    pub(super) fn document_rule(&self, rule: Rule, trace: &mut Vec<String>) -> RuleResult {
        if matches!(self.actor, Actor::Agent(_))
            && let Context::DocumentRuntime {
                allowed_folders,
                denied_folders,
                shared_folder,
            } = &self.facts.context
        {
            // A preset only sets the default. Explicit grants replace it.
            let shared = shared_folder.as_deref().filter(|_| {
                allowed_folders.is_empty() && self.facts.workspace.preset != Preset::Company
            });
            return self.runtime_document_rule(
                rule,
                allowed_folders,
                denied_folders,
                shared,
                trace,
            );
        }
        match rule {
            Rule::DocumentCreate => return self.document_create(trace),
            Rule::DocumentCommentManage => return self.document_manage_comment(trace),
            _ => {}
        }
        let Some(ResourceKind::Document(document)) = self.resource_kind() else {
            return Err(mismatch("This action needs a document."));
        };
        match rule {
            Rule::DocumentRead => {
                self.require(WorkspaceRead, trace)?;
                self.document_visible(document, trace)?;
                Ok(allow(
                    "document_readable",
                    "The actor can read this document.",
                ))
            }
            Rule::DocumentWrite => {
                self.document_writable(document, trace)?;
                Ok(allow(
                    "document_writable",
                    "The actor can edit this document.",
                ))
            }
            Rule::DocumentComment => {
                self.document_visible(document, trace)?;
                self.require(WorkspaceWrite, trace)?;
                Ok(allow(
                    "document_commentable",
                    "Readers with write access may comment.",
                ))
            }
            _ => Err(deny("unknown_action", "This is not a document action.")),
        }
    }

    /// Match the VFS folder policy after workspace membership. The engine's
    /// principal intersection runs afterward with the ordinary human rules.
    ///
    /// Granted folders limit both reads and writes. The shared folder is a
    /// default for writes: it leaves reads alone, and it covers what is in the
    /// folder but not the folder itself, so an agent cannot move or trash it.
    fn runtime_document_rule(
        &self,
        rule: Rule,
        allowed_folders: &[String],
        denied_folders: &[String],
        shared_folder: Option<&str>,
        trace: &mut Vec<String>,
    ) -> RuleResult {
        let doc = match self.resource_kind() {
            Some(ResourceKind::Document(doc)) => doc,
            Some(ResourceKind::DocumentComment {
                document: Some(doc),
                ..
            }) if matches!(rule, Rule::DocumentCommentManage) => doc,
            Some(ResourceKind::Workspace) if matches!(rule, Rule::DocumentCreate) => {
                return Err(deny(
                    "document_folder_grant_required",
                    "Agent writes require a granted document folder.",
                ));
            }
            _ => return Err(mismatch("This action needs a document.")),
        };
        if doc
            .chain
            .iter()
            .any(|node| denied_folders.contains(&node.id))
        {
            return Err(deny(
                "document_folder_denied",
                "A folder grant denies access to this document.",
            ));
        }
        let folders = if doc.is_folder {
            &doc.chain[..]
        } else {
            doc.chain.get(1..).unwrap_or_default()
        };
        let covered = folders
            .iter()
            .any(|node| allowed_folders.contains(&node.id));
        if !allowed_folders.is_empty() && !covered {
            return Err(deny(
                "document_folder_denied",
                "This document is outside the agent's granted folders.",
            ));
        }
        self.document_shares(doc, false, trace)?;
        if doc.is_system {
            return Err(deny(
                "system_document",
                "Agent identity and memory documents change through their own APIs.",
            ));
        }
        if matches!(rule, Rule::DocumentRead) {
            return Ok(allow(
                "document_readable",
                "The actor can read this document.",
            ));
        }
        let shared = shared_folder.is_some_and(|shared| {
            let inside = usize::from(!matches!(rule, Rule::DocumentCreate));
            doc.chain.iter().skip(inside).any(|node| node.id == shared)
        });
        if !covered && !shared {
            return Err(deny(
                "document_folder_grant_required",
                "Agent writes require a granted document folder.",
            ));
        }
        if matches!(rule, Rule::DocumentCreate) && !doc.is_folder {
            return Err(deny(
                "document_parent_not_folder",
                "Documents can only be created inside a folder.",
            ));
        }
        // Name the preset as the reason when only its default allows the write.
        let allow_write = |code, message| {
            if covered {
                allow(code, message)
            } else {
                allow(
                    "preset_shared_folder",
                    "Agents may write in the workspace's shared folder.",
                )
            }
        };
        if matches!(rule, Rule::DocumentComment) {
            return Ok(allow_write(
                "document_commentable",
                "The actor can comment in this folder.",
            ));
        }
        if matches!(self.resource_kind(), Some(ResourceKind::DocumentComment { owner_id: Some(owner), .. }) if owner == self.id)
        {
            return Ok(allow_write(
                "comment_owner",
                "The actor wrote this comment.",
            ));
        }
        self.document_shares(doc, true, trace)?;
        Ok(allow_write(
            "document_writable",
            "The actor can edit this document.",
        ))
    }

    /// Root create needs workspace write. Nested create additionally needs a
    /// writable folder, including its inherited sharing restrictions.
    fn document_create(&self, trace: &mut Vec<String>) -> RuleResult {
        self.require(WorkspaceWrite, trace)?;
        let parent = match self.resource_kind() {
            None | Some(ResourceKind::Workspace) => {
                return Ok(allow(
                    "document_create_root",
                    "Members may create documents at the root.",
                ));
            }
            Some(ResourceKind::Document(document)) => document,
            _ => return Err(mismatch("A document parent must be a document folder.")),
        };
        if !parent.is_folder {
            return Err(deny(
                "document_parent_not_folder",
                "Documents can only be created inside a folder.",
            ));
        }
        self.document_writable(parent, trace)?;
        Ok(allow(
            "document_parent_writable",
            "The actor can write in this folder.",
        ))
    }

    /// Comment authors and document editors can manage comments on readable
    /// documents. Editor failures are reported as comment ownership failures.
    fn document_manage_comment(&self, trace: &mut Vec<String>) -> RuleResult {
        let Some(ResourceKind::DocumentComment {
            owner_id,
            document: Some(document),
        }) = self.resource_kind()
        else {
            return Err(mismatch(
                "This action needs a document comment with its document.",
            ));
        };
        self.document_visible(document, trace)?;
        self.require(WorkspaceWrite, trace)?;
        if owner_id.as_deref() == Some(self.id) {
            return Ok(allow("comment_owner", "The actor wrote this comment."));
        }
        if self.document_writable(document, &mut Vec::new()).is_ok() {
            return Ok(allow(
                "document_editor",
                "Document editors may manage comments.",
            ));
        }
        Err(deny(
            "comment_owner_required",
            "Only the comment author or a document editor may change this comment.",
        ))
    }

    /// Whether a human may see the document. Sharing restricts every document.
    /// Agent identity and memory also need the agent's manager or an admin, the
    /// people `agent.read_identity` allows.
    fn document_visible(&self, document: &Document, trace: &mut Vec<String>) -> Check {
        self.document_shares(document, false, trace)?;
        if document.is_system {
            self.agent_manager(&document.agent_managers)?;
            trace.push("document:agent_manager".into());
        }
        Ok(())
    }

    /// Every shared ancestor restricts access. An admin has no override.
    fn document_shares(
        &self,
        document: &Document,
        editor_required: bool,
        trace: &mut Vec<String>,
    ) -> Check {
        for node in &document.chain {
            if node.shares.is_empty() || node.author_id.as_deref() == Some(self.id) {
                continue;
            }
            let role = node.shares.get(self.id).ok_or_else(|| deny(
                "document_not_shared",
                "This document is shared with specific people and the actor is not one of them.",
            ))?;
            if editor_required && *role != ShareRole::Editor {
                return Err(deny(
                    "document_editor_required",
                    "This document is shared with the actor as a viewer only.",
                ));
            }
        }
        trace.push("document:shares_ok".into());
        Ok(())
    }

    /// Check visibility first so later flags do not expose a hidden document.
    fn document_writable(&self, document: &Document, trace: &mut Vec<String>) -> Check {
        self.document_visible(document, trace)?;
        self.require(WorkspaceWrite, trace)?;
        if document.is_system {
            return Err(deny(
                "system_document",
                "Agent identity and memory documents change only through the agent identity endpoints.",
            ));
        }
        self.document_shares(document, true, trace)
    }
}
