//! Mini App Docs previews for the freshly verified Telegram actor.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::{
    domains::docs::Documents,
    http::handlers::spa::Spa,
    models::{docs, global_tables, workspaces},
};

use super::mini_app::{Session, workspace_url};

const PREVIEW_LIMIT: usize = 20;
const EXCERPT_LIMIT: usize = 1200;

/// Project the readable tree before counting or limiting results. Only a
/// selected active document is loaded with its content.
pub(super) async fn panel(session: &Session, target: Option<&str>) -> laravel::Result<Value> {
    let scope = session.workspace.scope();
    let documents = Documents::for_human(&session.workspace, &session.human);
    docs::inspect(scope, async || {
        let mut visible = documents.list(None, false).await?;
        if target.is_none() {
            visible.sort_unstable_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)));
        }
        let titles: BTreeMap<_, _> = visible
            .iter()
            .map(|row| (row.id.as_str(), row.title.as_str()))
            .collect();
        let parent = |id: Option<&str>| id.and_then(|id| titles.get(id).copied());
        if let Some(id) = target {
            // Reuse the same concealment and ancestry checks as the main Docs API.
            let row = documents.read(id).await?;
            let (attachments, comments) = docs::preview_counts(scope, &row.id).await?;
            let author = workspaces::participant(scope, &row.author_id)
                .await?
                .map(|user| user.name);
            let children = visible
                .iter()
                .filter(|child| child.parent_id.as_deref() == Some(id))
                .count();
            let updated = row.updated_at.map(|timestamp| timestamp.to_string());
            let (_, slug) = global_tables::telegram_workspace_label(scope).await?;
            let spa = laravel::resolve::<Spa>().await?;
            let path = workspace_url(spa.base_path(), &slug, "docs");
            let id = url::form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>();
            let web_url = format!("{path}?document={id}");
            return Ok(json!({
                "type": "document_detail", "id": row.id, "title": row.title,
                "is_folder": row.is_folder, "is_system": row.is_system,
                "parent": parent(row.parent_id.as_deref()), "author": author,
                "content_format": row.content_format,
                "content_excerpt": (!row.is_folder).then(|| excerpt(&row.content)),
                "children_count": children, "attachments_count": attachments, "comments_count": comments,
                "updated_at": updated, "web_url": web_url, "actions": ["open"]
            }));
        }

        let rows = &visible[..visible.len().min(PREVIEW_LIMIT)];
        let author_ids = rows.iter().map(|row| row.author_id.clone()).collect::<Vec<_>>();
        let authors = workspaces::participants(scope, &author_ids)
            .await?
            .into_iter()
            .map(|user| (user.id, user.name))
            .collect::<BTreeMap<_, _>>();
        let items: Vec<_> = rows
            .iter()
            .map(|row| {
                json!({
                    "id": row.id, "title": row.title, "is_folder": row.is_folder, "is_system": row.is_system,
                    "parent": parent(row.parent_id.as_deref()), "author": authors.get(&row.author_id),
                    "type": if row.is_folder { "folder" } else { &row.content_format },
                    "updated_at": row.updated_at.map(|timestamp| timestamp.to_string())
                })
            })
            .collect();
        Ok(json!({
            "type": "document_list", "total_count": visible.len(),
            "folder_count": visible.iter().filter(|row| row.is_folder).count(), "items": items
        }))
    })
    .await
}

/// Return bounded plain text using the same tag stripping as the PHP panel.
fn excerpt(content: &str) -> String {
    let plain = web::php_compat::strip_tags::strip_tags(content);
    let mut chars = plain.chars();
    let mut excerpt: String = chars.by_ref().take(EXCERPT_LIMIT).collect();
    if chars.next().is_some() {
        excerpt.push_str("...");
    }
    excerpt
}
