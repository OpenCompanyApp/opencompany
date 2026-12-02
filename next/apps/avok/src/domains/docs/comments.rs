//! Comment authorization and mutation within an already authorized workspace.

use laravel::{time::Timestamp, validation::InvalidInput};
use opencompany_authz::facts::ResourceKind;
use serde::Deserialize;

use super::{Documents, Tree, check_length, optional_length, present};
use crate::models::{
    docs::{self, Comment},
    workspace_scope::ScopedChanges,
};

/// Initial text and an optional reply target in the same document.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateComment {
    pub content: String,
    pub parent_id: Option<String>,
}

/// Edit text or change resolution while retaining the other state.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditComment {
    #[serde(default, deserialize_with = "present")]
    pub content: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub resolved: Option<bool>,
}

impl Documents {
    /// List comments only while the parent remains readable.
    pub async fn comments(&self, id: &str) -> laravel::Result<Vec<Comment>> {
        docs::inspect(&self.scope, async || {
            self.read(id).await?;
            docs::comments(&self.scope, id).await
        })
        .await
    }

    /// Resolve a comment through its readable document.
    pub async fn comment(&self, id: &str, comment: &str) -> laravel::Result<Comment> {
        docs::inspect(&self.scope, async || {
            self.read(id).await?;
            docs::comment(&self.scope, id, comment).await
        })
        .await
    }

    /// Store a comment or reply after checking the document's comment policy.
    pub async fn create_comment(&self, id: &str, input: CreateComment) -> laravel::Result<Comment> {
        check_length("content", &input.content, 1, 20000)?;
        optional_length("parent_id", input.parent_id.as_deref(), 1, 255)?;
        docs::mutate(&self.scope, async || {
            let tree = Tree::load(&self.scope).await?;
            let document = tree.find(id, Some(false))?;
            self.authorize(&tree, document, "document.comment")?;
            if let Some(parent) = &input.parent_id {
                docs::comment(&self.scope, id, parent).await?;
            }
            let now = Timestamp::now();
            let comment = docs::insert_comment(
                &self.scope,
                id,
                ScopedChanges::default()
                    .set(Comment::author_id, &self.actor)?
                    .set(Comment::parent_id, input.parent_id)?
                    .set(Comment::content, input.content)?
                    .set(Comment::created_at, now)?
                    .set(Comment::updated_at, now)?,
            )
            .await?;
            self.event("document.comment_created", id, &comment.id)
                .await?;
            Ok(comment)
        })
        .await
    }

    /// Update a comment with the author/editor decision checked under lock.
    pub async fn edit_comment(
        &self,
        id: &str,
        comment: &str,
        input: EditComment,
    ) -> laravel::Result<Comment> {
        optional_length("content", input.content.as_deref(), 1, 20000)?;
        if input.content.is_none() && input.resolved.is_none() {
            return Err(InvalidInput::new()
                .with("content", "Supply content or a resolution state.")
                .into());
        }
        docs::mutate(&self.scope, async || {
            self.manage_comment(id, comment).await?;
            let now = Timestamp::now();
            let mut changes = ScopedChanges::default().set(Comment::updated_at, now)?;
            if let Some(content) = input.content {
                changes = changes.set(Comment::content, content)?;
            }
            if let Some(resolved) = input.resolved {
                changes = changes
                    .set(Comment::resolved, resolved)?
                    .set(Comment::resolved_at, resolved.then_some(now))?
                    .set(
                        Comment::resolved_by_id,
                        resolved.then(|| self.actor.clone()),
                    )?;
            }
            let updated = docs::update_comment(&self.scope, id, comment, changes).await?;
            self.event("document.comment_updated", id, comment).await?;
            Ok(updated)
        })
        .await
    }

    /// Remove an authorized comment and allow the reply FK to cascade.
    pub async fn delete_comment(&self, id: &str, comment: &str) -> laravel::Result<()> {
        docs::mutate(&self.scope, async || {
            self.manage_comment(id, comment).await?;
            docs::delete_comment(&self.scope, comment).await?;
            self.event("document.comment_deleted", id, comment).await
        })
        .await
    }

    async fn manage_comment(&self, id: &str, comment: &str) -> laravel::Result<()> {
        let tree = Tree::load(&self.scope).await?;
        let document = tree.find(id, Some(false))?;
        self.authorize(&tree, document, "document.read")?;
        let row = docs::comment(&self.scope, id, comment).await?;
        self.enforce(
            "document.comment.manage",
            self.resource(
                comment,
                ResourceKind::DocumentComment {
                    owner_id: Some(row.author_id),
                    document: Some(tree.facts(document)?),
                },
            ),
        )
    }
}
