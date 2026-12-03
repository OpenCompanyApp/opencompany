//! Chat repository contracts against the adopted PostgreSQL schema.

use app::models::{
    chat::{self, ChannelKind, ChannelRole, MessagePage, NewMessage},
    files::{self, NewFile},
    workspace_scope::WorkspaceScope,
};
use laravel::{str::Uuid, testing::prelude::Application, time::Timestamp};

async fn scopes() -> laravel::Result<(WorkspaceScope, WorkspaceScope)> {
    let owner = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO public.workspaces (id, name, slug)
         VALUES ({owner}, 'Owner', 'chat-owner'), ({foreign}, 'Foreign', 'chat-foreign')"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO public.users (id, name, type) VALUES
         ('chat-a', 'Ada', 'human'), ('chat-b', 'Ben', 'human')"
    )
    .statement()
    .await?;
    Ok((WorkspaceScope::new(owner), WorkspaceScope::new(foreign)))
}

fn message(content: &str) -> NewMessage<'_> {
    NewMessage {
        author_id: "chat-a",
        content,
        reply_to_id: None,
        run_id: None,
        approval_id: None,
        now: Timestamp::now(),
    }
}

#[laravel::test]
async fn chat_children_and_files_do_not_resolve_in_another_workspace(
    _app: Application,
) -> laravel::Result<()> {
    let (owner, foreign) = scopes().await?;
    let channel =
        chat::insert_channel(&owner, "Private", ChannelKind::Private, None, "chat-a").await?;
    let member = chat::insert_member(&owner, &channel.id, "chat-a", ChannelRole::Admin)
        .await?
        .unwrap();
    let post = chat::insert_message(&owner, &channel.id, message("private"))
        .await?
        .unwrap();
    let emoji = chat::insert_reaction(&owner, &post.id, "chat-a", "👍")
        .await?
        .unwrap();
    let file = files::insert_file(
        &owner,
        NewFile {
            owner_id: "chat-a",
            name: "notes.txt",
            mime_type: "text/plain",
            size: 12,
            storage_disk: "local",
            storage_path: "files/notes.txt",
            chat_attachment_only: true,
        },
    )
    .await?;
    let attachment = chat::stage_attachment(&owner, &channel.id, &file.id)
        .await?
        .unwrap();
    let dm_channel = chat::insert_channel(&owner, "DM", ChannelKind::Dm, None, "chat-a").await?;
    let dm = chat::insert_dm(&owner, &dm_channel.id, "chat-a", "chat-b")
        .await?
        .unwrap();

    // Child predicates cannot be bypassed by presenting the right ID in another workspace.
    assert!(chat::channel(&foreign, &channel.id).await?.is_none());
    assert!(
        chat::membership(&foreign, &channel.id, "chat-a")
            .await?
            .is_none()
    );
    assert!(
        chat::message(&foreign, &channel.id, &post.id)
            .await?
            .is_none()
    );
    assert!(
        chat::reaction(&foreign, &post.id, &emoji.id)
            .await?
            .is_none()
    );
    assert!(
        chat::attachment(&foreign, &channel.id, &attachment.id)
            .await?
            .is_none()
    );
    assert!(
        chat::direct_message(&foreign, "chat-a", "chat-b")
            .await?
            .is_none()
    );
    assert!(files::file(&foreign, &file.id).await?.is_none());
    assert!(
        chat::insert_member(&foreign, &channel.id, "chat-b", ChannelRole::Member)
            .await?
            .is_none()
    );
    assert!(
        chat::insert_message(&foreign, &channel.id, message("foreign"))
            .await?
            .is_none()
    );
    assert!(
        chat::insert_reaction(&foreign, &post.id, "chat-b", "👍")
            .await?
            .is_none()
    );
    assert!(
        chat::stage_attachment(&foreign, &channel.id, &file.id)
            .await?
            .is_none()
    );
    assert!(
        chat::insert_dm(&foreign, &channel.id, "chat-a", "chat-b")
            .await?
            .is_none()
    );
    assert_eq!(chat::drop_member(&foreign, member.id).await?, 0);
    assert_eq!(
        chat::trash_message(&foreign, &post.id, "chat-a", Timestamp::now()).await?,
        0
    );
    assert_eq!(chat::drop_reaction(&foreign, &emoji.id).await?, 0);

    let other =
        chat::insert_channel(&foreign, "Other", ChannelKind::Private, None, "chat-b").await?;
    assert!(
        chat::stage_attachment(&foreign, &other.id, &file.id)
            .await?
            .is_none()
    );
    assert_eq!(
        chat::direct_message(&owner, "chat-b", "chat-a")
            .await?
            .unwrap()
            .id,
        dm.id
    );
    Ok(())
}

#[laravel::test]
async fn history_preserves_threads_unread_counts_and_literal_search(
    _app: Application,
) -> laravel::Result<()> {
    let (scope, _) = scopes().await?;
    let channel =
        chat::insert_channel(&scope, "Public", ChannelKind::Public, None, "chat-a").await?;
    let member = chat::insert_member(&scope, &channel.id, "chat-b", ChannelRole::Member)
        .await?
        .unwrap();
    let root = chat::insert_message(&scope, &channel.id, message("Delivery at 100%"))
        .await?
        .unwrap();
    let read = root.timestamp + laravel::time::Span::new().seconds(1);
    chat::mark_read(&scope, member.id, read).await?;

    let reply = chat::insert_message(
        &scope,
        &channel.id,
        NewMessage {
            reply_to_id: Some(&root.id),
            now: read + laravel::time::Span::new().seconds(1),
            ..message("DELIVERY at 1000 packages")
        },
    )
    .await?
    .unwrap();
    let current = chat::membership(&scope, &channel.id, "chat-b")
        .await?
        .unwrap();
    assert_eq!(chat::unread_count(&scope, &current).await?, 1);
    let history = chat::history(
        &scope,
        &channel.id,
        MessagePage {
            reply_to: Some(&root.id),
            ..Default::default()
        },
        25,
        None,
    )
    .await?;
    assert_eq!(
        history
            .items()
            .iter()
            .map(|message| &message.id)
            .collect::<Vec<_>>(),
        vec![&reply.id]
    );
    let search = chat::search(
        &scope,
        std::slice::from_ref(&channel.id),
        "delivery at 100%",
        25,
        None,
    )
    .await?;
    assert_eq!(
        search
            .items()
            .iter()
            .map(|message| &message.id)
            .collect::<Vec<_>>(),
        vec![&root.id]
    );

    // Trash removes a message from history without detaching its replies.
    chat::trash_message(&scope, &root.id, "chat-a", Timestamp::now()).await?;
    assert!(
        chat::message(&scope, &channel.id, &root.id)
            .await?
            .is_none()
    );
    assert_eq!(
        chat::message(&scope, &channel.id, &reply.id)
            .await?
            .unwrap()
            .reply_to_id
            .as_deref(),
        Some(root.id.as_str())
    );
    assert!(
        chat::search(&scope, &[channel.id], "delivery at 100%", 25, None)
            .await?
            .items()
            .is_empty()
    );
    Ok(())
}

#[laravel::test]
async fn failed_attachment_claim_rolls_back_the_message_and_prior_claim(
    _app: Application,
) -> laravel::Result<()> {
    let (scope, _) = scopes().await?;
    let channel =
        chat::insert_channel(&scope, "Uploads", ChannelKind::Private, None, "chat-a").await?;
    let first = files::insert_file(
        &scope,
        NewFile {
            owner_id: "chat-a",
            name: "notes.txt",
            mime_type: "text/plain",
            size: 12,
            storage_disk: "local",
            storage_path: "files/notes.txt",
            chat_attachment_only: true,
        },
    )
    .await?;
    let other = files::insert_file(
        &scope,
        NewFile {
            owner_id: "chat-b",
            name: "draft.txt",
            mime_type: "text/plain",
            size: 20,
            storage_disk: "local",
            storage_path: "files/draft.txt",
            chat_attachment_only: true,
        },
    )
    .await?;
    let first = chat::stage_attachment(&scope, &channel.id, &first.id)
        .await?
        .unwrap();
    let other = chat::stage_attachment(&scope, &channel.id, &other.id)
        .await?
        .unwrap();

    // A later rejection must leave the author's first file unclaimed.
    let result = chat::transaction(|| async {
        let locked = chat::lock_channel(&scope, &channel.id).await?.unwrap();
        let post = chat::insert_message(&scope, &locked.id, message("with uploads"))
            .await?
            .unwrap();
        assert!(chat::claim_attachment(&scope, &post, &first.id).await?);
        assert!(!chat::claim_attachment(&scope, &post, &other.id).await?);
        Err::<(), _>(laravel::Error::msg("Missing staged attachment."))
    })
    .await;
    assert!(result.is_err());
    let first_after = chat::attachment(&scope, &channel.id, &first.id)
        .await?
        .unwrap();
    assert!(first_after.message_id.is_none());
    assert!(
        chat::history(&scope, &channel.id, MessagePage::default(), 25, None)
            .await?
            .items()
            .is_empty()
    );

    // A retry can claim what was rolled back, once.
    chat::transaction(|| async {
        let locked = chat::lock_channel(&scope, &channel.id).await?.unwrap();
        let post = chat::insert_message(&scope, &locked.id, message("retry"))
            .await?
            .unwrap();
        assert!(chat::claim_attachment(&scope, &post, &first.id).await?);
        assert!(!chat::claim_attachment(&scope, &post, &first.id).await?);
        assert_eq!(
            chat::attachments(&scope, &post.id).await?[0].file_id,
            first.file_id
        );
        Ok(())
    })
    .await
}

#[laravel::test]
async fn tied_history_rows_have_stable_cursors_and_anchors(
    _app: Application,
) -> laravel::Result<()> {
    let (scope, _) = scopes().await?;
    let channel =
        chat::insert_channel(&scope, "History", ChannelKind::Public, None, "chat-a").await?;
    let now = Timestamp::now();
    for content in ["first", "second", "third"] {
        chat::insert_message(
            &scope,
            &channel.id,
            NewMessage {
                now,
                ..message(content)
            },
        )
        .await?;
    }
    let full = chat::history(&scope, &channel.id, MessagePage::default(), 25, None).await?;
    let first = chat::history(&scope, &channel.id, MessagePage::default(), 1, None).await?;
    let cursor = first.next_cursor().unwrap();
    let second = chat::history(
        &scope,
        &channel.id,
        MessagePage::default(),
        1,
        Some(&cursor),
    )
    .await?;
    let before = chat::history(
        &scope,
        &channel.id,
        MessagePage {
            before: Some(&first.items()[0]),
            ..Default::default()
        },
        1,
        None,
    )
    .await?;
    assert_eq!(first.items()[0].id, full.items()[0].id);
    assert_eq!(second.items()[0].id, full.items()[1].id);
    assert_eq!(before.items()[0].id, full.items()[1].id);
    Ok(())
}
