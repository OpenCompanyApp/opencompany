//! Messenger domain input rules shared by HTTP and runtime. Workspace
//! authorization, persistence and delivery belong to their respective services.

use std::{collections::BTreeSet, fmt};

mod access;
mod attachments;
mod channels;
pub(crate) use channels::join_general;
mod messages;
mod presence;
mod runtime;
mod transcripts;
pub(crate) use transcripts::{transcript, transcript_days};

pub use runtime::cancel_response_task;

pub use access::{ChatAccess, invalid, not_found};
pub use attachments::{CHAT_UPLOAD_LIMIT, resolve_attachment, stage_upload};
pub use channels::{
    create_channel, join_channel, leave_channel, mark_read, open_direct, unread_count,
};
pub use messages::{
    MessageActor, add_reaction, delete_message, edit_message, get_message, history, pin_message,
    post_message, remove_reaction, search_messages,
};
pub use presence::publish_member_presence;

#[cfg(test)]
mod tests;

/// A validated draft sent by the authenticated actor. Neither transport nor
/// runtime callers supply the author inside the draft.
#[derive(Debug)]
pub struct MessageDraft<'a> {
    content: &'a str,
    reply_to_id: Option<&'a str>,
    attachment_ids: &'a [String],
}

impl<'a> MessageDraft<'a> {
    /// Validate content and reference syntax. A scoped service validates
    /// ownership of the reply and staged files before publishing anything.
    pub fn new(
        content: &'a str,
        reply_to_id: Option<&'a str>,
        attachment_ids: &'a [String],
    ) -> Result<Self, InvalidDraft> {
        if content.contains('\0')
            || content.chars().count() > 100_000
            || (content.trim().is_empty() && attachment_ids.is_empty())
        {
            return Err(InvalidDraft::Content);
        }
        if reply_to_id.is_some_and(|id| !valid_id(id)) {
            return Err(InvalidDraft::Reply);
        }
        let unique: BTreeSet<_> = attachment_ids.iter().collect();
        if attachment_ids.len() > 10
            || unique.len() != attachment_ids.len()
            || attachment_ids.iter().any(|id| !valid_id(id))
        {
            return Err(InvalidDraft::Attachments);
        }
        Ok(Self {
            content,
            reply_to_id,
            attachment_ids,
        })
    }

    /// The original markdown, including whitespace.
    pub fn content(&self) -> &'a str {
        self.content
    }

    /// The optional parent ID, still requiring a scoped lookup.
    pub fn reply_to_id(&self) -> Option<&'a str> {
        self.reply_to_id
    }

    /// Distinct staging IDs, still requiring same-channel ownership checks.
    pub fn attachment_ids(&self) -> &'a [String] {
        self.attachment_ids
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.chars().count() <= 255 && !id.contains('\0')
}

/// Invalid fields suitable for a transport's validation response.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvalidDraft {
    Content,
    Reply,
    Attachments,
}

impl InvalidDraft {
    /// The stable input field name used by API validation.
    pub fn field(self) -> &'static str {
        match self {
            Self::Content => "content",
            Self::Reply => "reply_to_id",
            Self::Attachments => "attachment_ids",
        }
    }
}

impl fmt::Display for InvalidDraft {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Content => {
                "Provide message text or an attachment. Text must be at most 100,000 characters."
            }
            Self::Reply => "The reply ID is invalid.",
            Self::Attachments => "Supply at most 10 distinct attachment IDs.",
        })
    }
}

impl std::error::Error for InvalidDraft {}

/// A workspace participant's display name, as used in the existing composer.
pub struct MentionCandidate<'a> {
    pub id: &'a str,
    pub name: &'a str,
}

/// Match case-insensitive display names for the supplied candidates. IDs are
/// returned once in stable order. A mention never targets the sender.
pub fn mentioned_participants<'a>(
    content: &str,
    sender: &str,
    candidates: &[MentionCandidate<'a>],
) -> Vec<&'a str> {
    let lowercase = content.to_lowercase();
    let mentions: Vec<_> = lowercase
        .match_indices('@')
        .filter(|(index, _)| {
            !lowercase[..*index]
                .chars()
                .next_back()
                .is_some_and(name_character)
        })
        .map(|(index, _)| &lowercase[index + 1..])
        .collect();

    candidates
        .iter()
        .filter(|candidate| candidate.id != sender && !candidate.name.is_empty())
        .filter(|candidate| {
            let name = candidate.name.to_lowercase();
            mentions.iter().any(|mention| {
                mention
                    .strip_prefix(&name)
                    .is_some_and(|rest| !rest.chars().next().is_some_and(name_character))
            })
        })
        .map(|candidate| candidate.id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn name_character(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}
