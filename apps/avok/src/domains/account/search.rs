//! Workspace palette search. The domain resolves visibility with the same
//! policy used by Docs and Messenger before the repositories page matches.

use laravel::str::Uuid;
use serde::{Deserialize, Serialize};

use crate::{
    domains::{chat::ChatAccess, docs::Documents},
    http::auth::{AuthorizedWorkspace, Principal},
    models::{
        account::search,
        global_tables,
        tables_lists_page::{Page, PageRequest, page_directory},
    },
};

use super::valid_id;

/// The resource type selected by a palette query.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SearchKind {
    Users,
    Channels,
    Messages,
    Tasks,
    Documents,
}

/// Search matches expose only the fields required to display and open them.
#[derive(Serialize)]
pub(crate) struct SearchHit {
    id: String,
    #[serde(rename = "type")]
    kind: &'static str,
    title: Option<String>,
    excerpt: Option<String>,
    channel_id: Option<String>,
    user_type: Option<String>,
}

impl SearchHit {
    fn new(id: String, kind: &'static str, title: Option<String>, detail: Option<String>) -> Self {
        Self {
            id,
            kind,
            title,
            excerpt: detail.as_deref().map(excerpt),
            channel_id: None,
            user_type: None,
        }
    }
}

impl<T> Page<T> {
    fn project(self, hit: impl FnMut(T) -> SearchHit) -> Page<SearchHit> {
        Page {
            data: self.data.into_iter().map(hit).collect(),
            next: self.next,
            previous: self.previous,
        }
    }
}

/// Apply the area's policy and literal text filter before taking the page.
pub(crate) async fn workspace_search(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    term: &str,
    kind: SearchKind,
    user_type: Option<&str>,
    limit: u32,
    cursor: Option<&str>,
) -> laravel::Result<Page<SearchHit>> {
    let scope = workspace.scope();
    let id_page = || {
        PageRequest::<String, String>::parse(limit, cursor)?
            .validate_keys(|key, id| valid_id(id) && key == Some(id))
    };
    match kind {
        SearchKind::Users => {
            let page = id_page()?;
            let people = global_tables::search_workspace_people(scope, term, user_type).await?;
            Ok(
                page_directory(people, page, |row| (row.id.clone(), row.id.clone()))?.project(
                    |row| {
                        let mut hit = SearchHit::new(row.id, "user", Some(row.name), None);
                        hit.user_type = Some(row.kind);
                        hit
                    },
                ),
            )
        }
        SearchKind::Channels => {
            let page = id_page()?;
            let readable = readable_channels(workspace, principal).await?;
            Ok(search::channels(scope, &readable, term, page)
                .await?
                .project(|row| SearchHit::new(row.id, "channel", Some(row.name), row.description)))
        }
        SearchKind::Messages => {
            let page = id_page()?;
            let readable = readable_channels(workspace, principal).await?;
            Ok(search::messages(scope, &readable, term, page)
                .await?
                .project(|row| {
                    let mut hit = SearchHit::new(row.id, "message", None, Some(row.content));
                    hit.channel_id = Some(row.channel_id);
                    hit
                }))
        }
        SearchKind::Documents => {
            let page = id_page()?;
            let readable: Vec<_> = Documents::for_http(workspace, principal)
                .list(None, false)
                .await?
                .into_iter()
                .map(|row| row.id)
                .collect();
            Ok(search::documents(scope, &readable, term, page)
                .await?
                .project(|row| SearchHit::new(row.id, "document", Some(row.title), None)))
        }
        SearchKind::Tasks => {
            let page = PageRequest::<Uuid, Uuid>::parse(limit, cursor)?
                .validate_keys(|key, id| key == Some(id))?;
            let readable = readable_channels(workspace, principal).await?;
            Ok(search::tasks(scope, term, &readable, page)
                .await?
                .project(|row| {
                    SearchHit::new(row.id.to_string(), "task", Some(row.title), row.description)
                }))
        }
    }
}

async fn readable_channels(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
) -> laravel::Result<Vec<String>> {
    Ok(ChatAccess::human(workspace, principal.id())
        .readable_channels(None, None)
        .await?
        .into_iter()
        .map(|row| row.id)
        .collect())
}

/// Produce a short, plain-text excerpt. Ignore markup and preserve literal
/// comparison operators when the next character cannot start an HTML tag.
fn excerpt(detail: &str) -> String {
    let mut plain = String::new();
    let mut chars = detail.chars().peekable();
    let mut quoted = None;
    let mut in_tag = false;
    while let Some(ch) = chars.next() {
        if in_tag {
            match (quoted, ch) {
                (Some(quote), ch) if ch == quote => quoted = None,
                (None, '\'' | '"') => quoted = Some(ch),
                (None, '>') => in_tag = false,
                _ => {}
            }
        } else if ch == '<'
            && chars
                .peek()
                .is_some_and(|c| c.is_ascii_alphabetic() || "/!?".contains(*c))
        {
            in_tag = true;
        } else {
            plain.push(ch);
        }
    }
    if let Some((end, _)) = plain.char_indices().nth(240) {
        plain.truncate(end);
        plain.truncate(plain.trim_end().len());
        plain.push_str("...");
    }
    plain
}
