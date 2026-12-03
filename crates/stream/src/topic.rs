//! Named SPA topics and their scope selectors. Matching is independent of permission checks.

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Invalid identifier or namespaced event type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidName;

impl fmt::Display for InvalidName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("invalid stream identifier or event type")
    }
}

impl std::error::Error for InvalidName {}

/// Case-sensitive, opaque identifier used in routing and correlation.
#[derive(Clone, Debug, Deserialize, Eq, Hash, JsonSchema, PartialEq, Serialize)]
#[serde(try_from = "String")]
#[schemars(!try_from, rename = "StreamId")]
pub struct Id(
    #[schemars(
        length(min = 1, max = 128),
        regex(pattern = "^[A-Za-z0-9][A-Za-z0-9_-]*$")
    )]
    String,
);

/// Exact namespaced event type in the workspace log.
#[derive(Clone, Debug, Deserialize, Eq, Hash, JsonSchema, PartialEq, Serialize)]
#[serde(try_from = "String")]
#[schemars(!try_from)]
pub struct EventType(
    #[schemars(
        length(min = 3, max = 128),
        regex(pattern = "^[a-z][a-z0-9_]*(\\.[a-z][a-z0-9_]*)+$")
    )]
    String,
);

impl Id {
    /// Borrow the canonical identifier.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn validate(value: &str) -> Result<(), InvalidName> {
        if value.len() > 128 || !value.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            return Err(InvalidName);
        }
        if !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(InvalidName);
        }
        Ok(())
    }
}

impl EventType {
    /// Borrow the canonical event type.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn validate(value: &str) -> Result<(), InvalidName> {
        if value.len() > 128 || !value.contains('.') {
            return Err(InvalidName);
        }
        for word in value.split('.') {
            if !word.starts_with(|c: char| c.is_ascii_lowercase())
                || !word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                return Err(InvalidName);
            }
        }
        Ok(())
    }
}

macro_rules! parse_name {
    ($name:ident) => {
        impl TryFrom<String> for $name {
            type Error = InvalidName;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::validate(&value)?;
                Ok(Self(value))
            }
        }

        impl FromStr for $name {
            type Err = InvalidName;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::validate(value)?;
                Ok(Self(value.to_owned()))
            }
        }
    };
}

parse_name!(Id);
parse_name!(EventType);

/// A subscription selector or a concrete routing key supplied by a trusted producer.
///
/// Workspace scope is bound at connection time. Topic identifiers never grant object
/// access. The gateway derives concrete keys from trusted domain metadata.
#[derive(Clone, Debug, Deserialize, Eq, Hash, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "name")]
pub enum Topic {
    /// Durable message creation in a channel.
    #[serde(rename = "chat.message.created")]
    ChatMessageCreated { channel_id: Id },
    /// Best-effort agent reply previews in a channel.
    #[serde(rename = "chat.reply.stream")]
    ChatReplyStream { channel_id: Id },
    /// Best-effort typing states in a channel.
    #[serde(rename = "chat.typing")]
    ChatTyping { channel_id: Id },
    /// Workspace presence, including initial roster and subsequent changes.
    #[serde(rename = "workspace.presence")]
    WorkspacePresence,
    /// Durable task lifecycle. Absent task ID selects the authorized workspace task feed.
    #[serde(rename = "task.updated")]
    TaskUpdated {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_id: Option<Id>,
    },
    /// Durable agent status transitions.
    #[serde(rename = "agent.status.updated")]
    AgentStatusUpdated,
    /// Durable approval creation and resolution. A missing ID selects the workspace feed.
    #[serde(rename = "approval.updated")]
    ApprovalUpdated {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval_id: Option<Id>,
    },
    /// Durable notifications for the current identity in this workspace.
    #[serde(rename = "notification.created")]
    NotificationCreated,
    /// Durable object invalidations, including VFS writes and change-set items.
    #[serde(rename = "object.changed")]
    ObjectChanged,
    /// Durable run activity and final state for a waitable run or ask.
    #[serde(rename = "run.updated")]
    RunUpdated { run_id: Id },
    /// Durable lifecycle for a waitable change set.
    #[serde(rename = "change_set.updated")]
    ChangeSetUpdated { change_set_id: Id },
    /// Best-effort signals for an approved computer session.
    #[serde(rename = "computer.frame")]
    ComputerFrame { computer_id: Id },
    /// Authorized durable events of one exact log type.
    #[serde(rename = "workspace.event")]
    WorkspaceEvent { event_type: EventType },
}

impl Topic {
    /// Match a selector against a concrete route within the same bound workspace.
    ///
    /// An absent task or approval ID is valid only on the selector side. Callers must
    /// authorize each matched delivery against the actual subscriber and event subject.
    pub fn matches(&self, concrete: &Self) -> bool {
        match (self, concrete) {
            (
                Self::TaskUpdated { task_id },
                Self::TaskUpdated {
                    task_id: Some(actual),
                },
            ) => task_id.as_ref().is_none_or(|id| id == actual),
            (
                Self::ApprovalUpdated { approval_id },
                Self::ApprovalUpdated {
                    approval_id: Some(actual),
                },
            ) => approval_id.as_ref().is_none_or(|id| id == actual),
            (Self::TaskUpdated { .. } | Self::ApprovalUpdated { .. }, _) => false,
            _ => self == concrete,
        }
    }

    /// Whether this topic participates in event-log resume and replay.
    pub const fn is_durable(&self) -> bool {
        !matches!(
            self,
            Self::ChatReplyStream { .. }
                | Self::ChatTyping { .. }
                | Self::WorkspacePresence
                | Self::ComputerFrame { .. }
        )
    }
}
