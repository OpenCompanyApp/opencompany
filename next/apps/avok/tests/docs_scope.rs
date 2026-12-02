//! Every document table stays behind WorkspaceScope, including child writes.

use app::models::{
    docs::{Attachment, Comment, Document, Permission, Version},
    workspace_scope::{ScopedChanges, WorkspaceScope},
};
use laravel::{str::Uuid, testing::prelude::*};

#[path = "support/identity.rs"]
mod identity;

#[laravel::test]
async fn foreign_document_and_children_cannot_be_read_or_mutated(_app: Application) {
    // Use known keys in a foreign workspace to exercise the scope boundary
    // directly, independently of HTTP membership and document sharing.
    let allowed = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let actor = "docs-scope-actor";
    identity::actor_in_workspace(actor, allowed, "member")
        .await
        .unwrap();
    identity::actor_in_workspace(actor, foreign, "member")
        .await
        .unwrap();
    let id = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO public.documents (id, workspace_id, title, content, author_id)
         VALUES ({id}, {foreign}, 'Private document', 'body', {actor})"
    )
    .insert()
    .await
    .unwrap();

    let comment = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO public.document_comments (id, document_id, author_id, content)
         VALUES ({comment}, {id}, {actor}, 'secret')"
    )
    .insert()
    .await
    .unwrap();
    let attachment = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO public.document_attachments
         (id, document_id, filename, original_name, mime_type, size, url, uploaded_by_id)
         VALUES ({attachment}, {id}, 'notes.txt', 'notes.txt', 'text/plain', 4, '/storage/notes.txt', {actor})"
    ).insert().await.unwrap();
    let version = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO public.document_versions
         (id, document_id, title, content, author_id, version_number)
         VALUES ({version}, {id}, 'title', 'body', {actor}, 1)"
    )
    .insert()
    .await
    .unwrap();
    let permission = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO public.document_permissions (id, document_id, user_id, role)
         VALUES ({permission}, {id}, {actor}, 'viewer')"
    )
    .insert()
    .await
    .unwrap();

    let scope = WorkspaceScope::new(allowed);
    let owner = WorkspaceScope::new(foreign);
    macro_rules! deny {
        ($model:ty, $key:expr, $column:expr, $value:expr) => {
            assert!(owner.find::<$model>($key.clone()).await.unwrap().is_some());
            assert!(scope.find::<$model>($key.clone()).await.unwrap().is_none());
            assert_eq!(
                WorkspaceScope::update::<$model>(
                    &scope,
                    $key.clone(),
                    ScopedChanges::default().set($column, $value).unwrap(),
                )
                .await
                .unwrap(),
                0
            );
            assert_eq!(
                WorkspaceScope::delete::<$model>(&scope, $key.clone())
                    .await
                    .unwrap(),
                0
            );
        };
    }
    deny!(Document, id, Document::title, "forged");
    deny!(Comment, comment, Comment::content, "forged");
    deny!(Attachment, attachment, Attachment::original_name, "forged");
    deny!(Version, version, Version::title, "forged");
    deny!(Permission, permission, Permission::role, "editor");

    macro_rules! deny_child_insert {
        ($model:ty) => {
            assert!(
                WorkspaceScope::create::<$model>(
                    &scope,
                    Uuid::new_v4().to_string(),
                    id.clone(),
                    ScopedChanges::default(),
                )
                .await
                .unwrap()
                .is_none()
            );
        };
    }
    deny_child_insert!(Comment);
    deny_child_insert!(Attachment);
    deny_child_insert!(Version);
    deny_child_insert!(Permission);
}
