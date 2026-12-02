//! API-safe projections of authorized documents and children.

use std::collections::{BTreeMap, BTreeSet};

use laravel::{
    http::{IntoResponse, Json, Response, StatusCode},
    time::Timestamp,
};
use serde_json::{Value, json};

use crate::{
    domains::docs::version_token,
    models::{
        docs::{Comment, Document, Version},
        workspace_scope::WorkspaceScope,
        workspaces,
    },
};

/// Public author details resolved after access to the parent resource is checked.
pub(super) struct Authors(BTreeMap<String, Value>);

impl Authors {
    pub async fn load<'a>(
        scope: &WorkspaceScope,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> laravel::Result<Self> {
        let ids = ids.into_iter().map(str::to_owned).collect::<BTreeSet<_>>();
        let participants =
            workspaces::participants(scope, &ids.into_iter().collect::<Vec<_>>()).await?;
        Ok(Self(participants.into_iter().map(|author| {
            let resource = json!({"id": author.id, "type": author.kind, "name": author.name, "avatar_url": author.avatar});
            (author.id, resource)
        }).collect()))
    }

    pub fn get(&self, id: &str) -> Option<&Value> {
        self.0.get(id)
    }
}

pub(super) fn timestamp(value: Option<Timestamp>) -> Option<String> {
    value.map(|time| time.to_string())
}

pub(super) fn summary(doc: &Document, authors: &Authors) -> Value {
    json!({
        "id": doc.id, "title": doc.title, "parent_id": doc.parent_id,
        "is_folder": doc.is_folder, "is_system": doc.is_system,
        "color": doc.color, "icon": doc.icon, "author": authors.get(&doc.author_id),
        "created_at": timestamp(doc.created_at), "updated_at": timestamp(doc.updated_at),
        "deleted_at": timestamp(doc.deleted_at)
    })
}

/// A single resource or precondition problem with its current strong ETag.
pub(super) async fn document(
    scope: &WorkspaceScope,
    doc: Document,
    status: StatusCode,
) -> laravel::Result<Response> {
    let authors = Authors::load(scope, [doc.author_id.as_str()]).await?;
    let token = version_token(&doc);
    let mut body = summary(&doc, &authors);
    body["content"] = json!(doc.content);
    body["content_format"] = json!(doc.content_format);
    body["version"] = json!(token);
    let body = match status {
        StatusCode::PRECONDITION_REQUIRED => json!({
            "message": "Content updates must include the document version they are based on.",
            "code": "precondition_required", "document": body
        }),
        StatusCode::PRECONDITION_FAILED => json!({
            "message": "This document changed since you opened it. Reload to see the latest version before saving.",
            "code": "precondition_failed", "document": body
        }),
        _ => body,
    };
    Ok((status, [("etag", format!("\"{token}\""))], Json(body))
        .into_response()
        .into())
}

pub(super) fn comment(comment: Comment, authors: &Authors) -> Value {
    json!({
        "id": comment.id, "document_id": comment.document_id, "parent_id": comment.parent_id,
        "content": comment.content, "author": authors.get(&comment.author_id), "resolved": comment.resolved,
        "resolved_by": comment.resolved_by_id.as_deref().and_then(|id| authors.get(id)),
        "resolved_at": timestamp(comment.resolved_at), "created_at": timestamp(comment.created_at),
        "updated_at": timestamp(comment.updated_at)
    })
}

pub(super) fn version(version: Version, authors: &Authors) -> Value {
    json!({
        "id": version.id, "document_id": version.document_id, "title": version.title,
        "content": version.content, "content_format": version.content_format,
        "version_number": version.version_number, "change_description": version.change_description,
        "author": authors.get(&version.author_id), "created_at": timestamp(version.created_at)
    })
}
