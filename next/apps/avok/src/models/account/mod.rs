//! Workspace-owned inbox and search projections. Queries begin with the
//! workspace capability and inbox queries also require the recipient.

pub(crate) mod fixtures;
mod inbox;
pub(crate) mod search;
pub(crate) mod sessions;

pub(crate) use inbox::{
    NewNotification, Notification, inbox_page, insert_notification, mark_all, set_read,
    transaction, unread,
};
