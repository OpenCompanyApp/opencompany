//! Chat's OpenAPI projections. Storage paths, role facts and staging ownership
//! are internal and never enter a wire object.

use serde_json::{Value, json};

use crate::{
    domains::chat::ChatAccess,
    models::{
        chat::{self, Attachment, Channel, Message, Reaction},
        files::{self, WorkspaceFile},
        workspace_scope::WorkspaceScope,
        workspaces::{Participant, participant, participants},
    },
};

/// Build a participant from the identity-owned workspace directory.
pub(super) fn person(person: &Participant) -> Value {
    json!({
        "id": person.id,
        "name": person.name,
        "type": person.kind,
        "avatar_url": person.avatar,
        "agent_type": person.agent_type.as_deref().map(|kind| kind.replace('-', "_")),
        "status": person.status,
        "presence": person.presence,
    })
}

/// Render a readable channel, loading its visible directory entries and latest
/// message under the same workspace scope.
pub(super) async fn channel(access: &ChatAccess<'_>, row: &Channel) -> laravel::Result<Value> {
    let scope = access.scope();
    let ids = chat::members(scope, &row.id)
        .await?
        .into_iter()
        .map(|member| member.user_id)
        .collect::<Vec<_>>();
    let people = participants(scope, &ids).await?;
    let latest = if let Some(message) = chat::latest_message(scope, &row.id).await? {
        json!({
            "id": message.id,
            "content": message.content,
            "created_at": message.created_at.to_string(),
            "author": author(scope, &message).await?,
        })
    } else {
        Value::Null
    };
    Ok(json!({
        "id": row.id,
        "name": row.name,
        "type": row.r#type,
        "description": row.description,
        "external_provider": row.external_provider,
        "members": people.iter().map(person).collect::<Vec<_>>(),
        "latest_message": latest,
    }))
}

/// Render one authorized message plus its reactions and Files placements.
pub(super) async fn message(scope: &WorkspaceScope, row: &Message) -> laravel::Result<Value> {
    let mut attachments = Vec::new();
    for attached in chat::attachments(scope, &row.id).await? {
        if let Some(file) = files::file(scope, &attached.file_id).await? {
            attachments.push(attachment(scope, &attached, &file)?);
        }
    }
    let reactions = chat::reactions(scope, &row.id).await?;
    Ok(json!({
        "id": row.id,
        "channel_id": row.channel_id,
        "author": author(scope, row).await?,
        "content": row.content,
        "created_at": row.created_at.to_string(),
        "reply_to_id": row.reply_to_id,
        "pinned_at": row.pinned_at.map(|timestamp| timestamp.to_string()),
        "run_id": row.agent_run_id,
        "approval_id": row.approval_request_id,
        "attachments": attachments,
        "reactions": reactions.iter().map(reaction).collect::<Vec<_>>(),
    }))
}

/// Reactions expose only their stable key, glyph and author ID.
pub(super) fn reaction(row: &Reaction) -> Value {
    json!({"id": row.id, "emoji": row.emoji, "user_id": row.user_id})
}

/// An attachment URL always leads back through channel authorization.
pub(super) fn attachment(
    scope: &WorkspaceScope,
    row: &Attachment,
    file: &WorkspaceFile,
) -> laravel::Result<Value> {
    Ok(json!({
        "id": row.id,
        "name": file.name,
        "mime_type": file.mime_type.as_deref().unwrap_or("application/octet-stream"),
        "size_bytes": file.size.unwrap_or_default().max(0),
        "download_url": laravel::url::route(super::download_attachment, [
            ("workspace", scope.id().to_string()),
            ("channel", row.channel_id.clone()),
            ("attachment", row.id.clone()),
        ])?,
    }))
}

async fn author(scope: &WorkspaceScope, message: &Message) -> laravel::Result<Option<Value>> {
    Ok(participant(scope, &message.author_id)
        .await?
        .as_ref()
        .map(person))
}
