//! Backend-neutral Docs fixtures mirrored from the PHP DocsSeeder.

use crate::{
    domains::docs::{Create, Documents, Format},
    http::auth::AuthorizedWorkspace,
    models::docs,
};

/// Create the stable folder, nested document, draft and original snapshot.
/// Retry against the same fixture workspace without duplicating any rows.
pub(super) async fn seed(workspace: &AuthorizedWorkspace, owner: &str) -> laravel::Result<()> {
    let scope = workspace.scope();
    let service = Documents::for_human(workspace, owner);
    docs::mutate(scope, async || {
        let folder = fixture(&service, "Docs Fixture Folder", "", None, true).await?;
        let mut document = fixture(
            &service,
            "Docs Fixture",
            "Current draft about the lighthouse.",
            None,
            false,
        )
        .await?;
        fixture(
            &service,
            "Nested Fixture",
            "Nested content",
            Some(folder.id),
            false,
        )
        .await?;
        if docs::versions(scope, &document.id).await?.is_empty() {
            document.content = "The original lighthouse draft.".to_owned();
            docs::snapshot(scope, &document, owner, Some("Initial draft"), None).await?;
        }
        Ok(())
    })
    .await
}

/// Reuse an existing named fixture in the selected workspace.
async fn fixture(
    service: &Documents,
    title: &str,
    content: &str,
    parent_id: Option<String>,
    is_folder: bool,
) -> laravel::Result<docs::Document> {
    if let Some(document) = service
        .list(None, false)
        .await?
        .into_iter()
        .find(|row| row.title == title)
    {
        return service.read(&document.id).await;
    }
    service
        .create(Create {
            title: title.into(),
            content: Some(content.into()),
            parent_id,
            is_folder,
            content_format: Format::Markdown,
            icon: None,
            color: None,
            viewer_ids: Vec::new(),
            editor_ids: Vec::new(),
        })
        .await
}
