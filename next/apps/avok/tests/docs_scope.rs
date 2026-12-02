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

#[laravel::test]
async fn vfs_agent_writes_require_folder_grants_and_the_represented_humans_access(
    _app: Application,
) {
    use app::{
        domains::docs::{Create, Documents, Edit, Format, Save, version_token},
        http::auth::AuthorizedWorkspace,
    };

    let workspace = Uuid::new_v4();
    let owner = "docs-agent-owner";
    let viewer = "docs-agent-viewer";
    let agent = "docs-worker";
    identity::actor_in_workspace(owner, workspace, "member")
        .await
        .unwrap();
    identity::actor_in_workspace(viewer, workspace, "viewer")
        .await
        .unwrap();
    laravel::db::query!(
        "INSERT INTO public.users (id, name, type, workspace_id) VALUES ({agent}, 'Docs Worker', 'agent', {workspace})"
    ).insert().await.unwrap();

    let folder_id = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO public.documents (id, workspace_id, title, content, author_id, is_folder)
         VALUES ({folder_id}, {workspace}, 'Knowledge', '', {owner}, true)"
    )
    .insert()
    .await
    .unwrap();
    let human = AuthorizedWorkspace::read_for_human(owner, workspace)
        .await
        .unwrap();
    let scope = human.scope();
    let input = || Create {
        title: "Agent notes".into(),
        content: Some("The pending entries are literal.".into()),
        content_format: Format::Markdown,
        parent_id: Some(folder_id.clone()),
        is_folder: false,
        color: None,
        icon: None,
        viewer_ids: vec![],
        editor_ids: vec![],
    };
    let ungranted = Documents::for_agent(scope, agent, Some(owner))
        .await
        .unwrap();
    assert!(ungranted.read(&folder_id).await.is_ok());
    assert!(ungranted.create(input()).await.is_err());

    let grant = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO public.agent_permissions (id, agent_id, scope_type, scope_key, permission)
         VALUES ({grant}, {agent}, 'folder', {folder_id}, 'allow')"
    )
    .insert()
    .await
    .unwrap();
    let limited = Documents::for_agent(scope, agent, Some(viewer))
        .await
        .unwrap();
    assert!(limited.create(input()).await.is_err());

    let service = Documents::for_agent(scope, agent, Some(owner))
        .await
        .unwrap();
    let doc = service.create(input()).await.unwrap();
    // The agent can only search its granted folder. The readable literal
    // match has no chunks. The other match comes from the full-text index.
    let pending = Uuid::new_v4().to_string();
    let outside = Uuid::new_v4().to_string();
    let workspace_id = scope.id();
    laravel::db::query!(
        "INSERT INTO public.documents (id, workspace_id, title, content, author_id, parent_id)
         VALUES ({pending}, {workspace_id}, 'Unindexed', 'pending literal match', {owner}, {folder_id}),
                ({outside}, {workspace_id}, 'Outside grant', 'pending literal match', {owner}, NULL)"
    )
    .insert()
    .await
    .unwrap();
    assert!(service.read(&pending).await.is_ok());
    assert!(service.read(&outside).await.is_err());
    let hits = service.search("pending literal").await.unwrap();
    let ids = hits.iter().map(|hit| hit.id.as_str()).collect::<Vec<_>>();
    assert_eq!(ids, [pending.as_str(), doc.id.as_str()]);

    let token = version_token(&doc);
    let edit = || Edit {
        content: Some(Some("second".into())),
        ..Edit::default()
    };
    let saved = service.edit(&doc.id, edit(), Some(&token)).await.unwrap();
    assert!(matches!(saved, Save::Saved(_)));
    let stale = service.edit(&doc.id, edit(), Some(&token)).await.unwrap();
    assert!(
        matches!(stale, Save::Conflict { current, missing_base: false } if current.content == "second")
    );

    let deny = Uuid::new_v4().to_string();
    let id = doc.id;
    laravel::db::query!(
        "INSERT INTO public.agent_permissions (id, agent_id, scope_type, scope_key, permission)
         VALUES ({deny}, {agent}, 'folder', {id}, 'deny')"
    )
    .insert()
    .await
    .unwrap();
    let service = Documents::for_agent(scope, agent, Some(owner))
        .await
        .unwrap();
    assert!(service.read(&id).await.is_err());
    assert!(service.trash(&folder_id).await.is_err());
}
