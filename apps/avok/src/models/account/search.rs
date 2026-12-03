//! Candidate queries for the account palette. Channel and document IDs are
//! prefiltered by their owning domain before executing a bounded search.

use laravel::{db::Condition, str::Uuid};

use crate::models::{
    chat::{Channel, Message},
    docs::{Document, DocumentHeader},
    runtime::RunTask,
    tables_lists_page::{Page, PageRequest, page_by},
    workspace_scope::WorkspaceScope,
};

/// Find literal matches in readable channels by stable ID.
pub(crate) async fn channels(
    scope: &WorkspaceScope,
    readable: &[String],
    term: &str,
    page: PageRequest<String, String>,
) -> laravel::Result<Page<Channel>> {
    let query = scope.query::<Channel>().filter(
        Channel::id.expr().is_in(readable.to_vec())
            & (Channel::name.contains(term) | Channel::description.contains(term)),
    );
    page_by(
        query,
        page,
        Channel::id.expr(),
        Channel::id.expr(),
        false,
        |row| (Some(row.id.clone()), row.id.clone()),
    )
    .await
}

/// Search only live messages whose channel is readable.
pub(crate) async fn messages(
    scope: &WorkspaceScope,
    readable: &[String],
    term: &str,
    page: PageRequest<String, String>,
) -> laravel::Result<Page<Message>> {
    let query = scope.query::<Message>().filter(
        Message::channel_id.expr().is_in(readable.to_vec())
            & Message::deleted_at.is_null()
            & Message::content.contains(term),
    );
    page_by(
        query,
        page,
        Message::id.expr(),
        Message::id.expr(),
        false,
        |row| (Some(row.id.clone()), row.id.clone()),
    )
    .await
}

/// Search readable active document titles or contents, including folders.
pub(crate) async fn documents(
    scope: &WorkspaceScope,
    readable: &[String],
    term: &str,
    page: PageRequest<String, String>,
) -> laravel::Result<Page<DocumentHeader>> {
    let query = scope.query::<DocumentHeader>().filter(
        DocumentHeader::id.expr().is_in(readable.to_vec())
            & DocumentHeader::deleted_at.is_null()
            & (DocumentHeader::title.contains(term) | Document::content.contains(term)),
    );
    page_by(
        query,
        page,
        DocumentHeader::id.expr(),
        DocumentHeader::id.expr(),
        false,
        |row| (Some(row.id.clone()), row.id.clone()),
    )
    .await
}

/// Read task titles and descriptions under the workspace task visibility
/// rule, which is also used by the workspace's task listing.
pub(crate) async fn tasks(
    scope: &WorkspaceScope,
    term: &str,
    readable: &[String],
    page: PageRequest<Uuid, Uuid>,
) -> laravel::Result<Page<RunTask>> {
    let channel: Condition =
        RunTask::channel_id.is_null() | RunTask::channel_id.expr().is_in(readable.to_vec());
    let query = scope
        .query::<RunTask>()
        .filter(channel & (RunTask::title.contains(term) | RunTask::description.contains(term)));
    page_by(
        query,
        page,
        RunTask::id.expr(),
        RunTask::id.expr(),
        false,
        |row| (Some(row.id), row.id),
    )
    .await
}
