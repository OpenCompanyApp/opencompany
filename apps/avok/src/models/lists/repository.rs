//! Scoped list persistence. Tree and workflow invariants live in the domain.

use laravel::{
    Result,
    numeric::Decimal,
    str::Uuid,
    time::civil::{Date, DateTime},
};
use serde_json::Value;

use super::{
    ListItem, ListItemCollaborator, ListItemComment, ListStatus, ListTemplate, RoutineChannel,
};
use crate::models::{
    tables::repository::found,
    tables_lists_page::{Page, PageRequest, page_by},
    workspace_scope::{ScopedChanges, ScopedQuery, WorkspaceScope},
};

/// Find an item with its exact trash state, or either state when unspecified.
pub(crate) async fn item(
    scope: &WorkspaceScope,
    id: &str,
    trashed: Option<bool>,
) -> Result<ListItem> {
    let mut query = scope.query::<ListItem>().filter(ListItem::id.eq(id));
    if let Some(trashed) = trashed {
        query = query.filter(trash_state(trashed));
    }
    found(query.first().await?)
}

fn trash_state(trashed: bool) -> laravel::db::Condition {
    if trashed {
        ListItem::deleted_at.is_not_null()
    } else {
        ListItem::deleted_at.is_null()
    }
}

pub(crate) async fn item_page(
    scope: &WorkspaceScope,
    trashed: bool,
    folder: Option<bool>,
    parent: Option<&str>,
    page: PageRequest<i32, String>,
) -> Result<Page<ListItem>> {
    let mut query = scope.query::<ListItem>().filter(trash_state(trashed));
    if let Some(folder) = folder {
        query = query.filter(ListItem::is_folder.eq(folder));
    }
    if let Some(parent) = parent {
        let project = item(scope, parent, None).await?;
        found(project.is_folder.then_some(()))?;
        query = query.filter(ListItem::parent_id.eq(parent));
    }
    page_by(
        query,
        page,
        ListItem::position.expr(),
        ListItem::id.expr(),
        false,
        |row| (Some(row.position), row.id.clone()),
    )
    .await
}

/// Resolve the PHP Ruby project's root or nested folder listing.
pub(crate) async fn ruby_projects(
    scope: &WorkspaceScope,
    parent: Option<&str>,
) -> Result<Vec<ListItem>> {
    let parent = match parent {
        Some(id) => ListItem::parent_id.eq(id),
        None => ListItem::parent_id.is_null(),
    };
    scope
        .query::<ListItem>()
        .filter(ListItem::is_folder.eq(true) & trash_state(false) & parent)
        .order_by(ListItem::position.asc())
        .order_by(ListItem::id.asc())
        .limit(1000)
        .get()
        .await
}

/// Return the count of active leaf items directly under the scoped project.
pub(crate) async fn project_item_count(scope: &WorkspaceScope, project: &str) -> Result<u64> {
    scope
        .query::<ListItem>()
        .filter(
            ListItem::parent_id.eq(project) & ListItem::is_folder.eq(false) & trash_state(false),
        )
        .count()
        .await
}

/// Return live children or members of the selected trash batch under a parent.
pub(crate) async fn children(
    scope: &WorkspaceScope,
    parent: &str,
    batch: Option<&str>,
) -> Result<Vec<ListItem>> {
    let mut query = scope
        .query::<ListItem>()
        .filter(ListItem::parent_id.eq(parent) & trash_state(batch.is_some()));
    if let Some(batch) = batch {
        query = query.filter(ListItem::trash_batch_id.eq(batch));
    }
    query.order_by(ListItem::id.asc()).get().await
}

/// Detect any child regardless of trash state, including malformed legacy leaves.
pub(crate) async fn has_children(scope: &WorkspaceScope, id: &str) -> Result<bool> {
    Ok(scope
        .query::<ListItem>()
        .filter(ListItem::parent_id.eq(id))
        .first()
        .await?
        .is_some())
}

pub(crate) async fn next_position(
    scope: &WorkspaceScope,
    parent: Option<&str>,
    folder: bool,
    status: &str,
) -> Result<i32> {
    let parent = parent.map_or_else(
        || ListItem::parent_id.is_null(),
        |id| ListItem::parent_id.eq(id),
    );
    let mut query = scope
        .query::<ListItem>()
        .filter(parent & ListItem::is_folder.eq(folder) & trash_state(false));
    if !folder {
        query = query.filter(ListItem::status.eq(status));
    }
    query
        .order_by(ListItem::position.desc())
        .first()
        .await?
        .map_or(0, |row| row.position)
        .checked_add(1)
        .ok_or_else(|| laravel::Error::msg("List item position limit reached."))
}

/// Fields an item can change while retaining its creator and workspace owner.
#[derive(Clone, Debug)]
pub(crate) struct ItemFields {
    pub title: String,
    pub description: String,
    pub parent_id: Option<String>,
    pub status: String,
    pub priority: String,
    pub assignee_id: Option<String>,
    pub channel_id: Option<String>,
    pub due_date: Option<Date>,
    pub position: i32,
    pub completed_at: Option<DateTime>,
    pub estimated_cost: Option<Decimal>,
}

impl From<&ListItem> for ItemFields {
    fn from(item: &ListItem) -> Self {
        Self {
            title: item.title.clone(),
            description: item.description.clone(),
            parent_id: item.parent_id.clone(),
            status: item.status.clone(),
            priority: item.priority.clone(),
            assignee_id: item.assignee_id.clone(),
            channel_id: item.channel_id.clone(),
            due_date: item.due_date,
            position: item.position,
            completed_at: item.completed_at,
            estimated_cost: item.estimated_cost.clone(),
        }
    }
}

/// Render the database fields of a new item without inserting it.
pub(crate) fn draft_item(
    scope: &WorkspaceScope,
    id: String,
    creator: &str,
    folder: bool,
    fields: ItemFields,
    at: DateTime,
) -> ListItem {
    ListItem {
        __connection: Default::default(),
        id,
        workspace_id: scope.id(),
        creator_id: Some(creator.to_owned()),
        is_folder: folder,
        created_on: Some(at),
        updated_on: Some(at),
        deleted_at: None,
        deleted_by: None,
        trash_batch_id: None,
        title: fields.title,
        description: fields.description,
        parent_id: fields.parent_id,
        status: fields.status,
        priority: fields.priority,
        assignee_id: fields.assignee_id,
        channel_id: fields.channel_id,
        due_date: fields.due_date,
        position: fields.position,
        completed_at: fields.completed_at,
        estimated_cost: fields.estimated_cost,
    }
}

/// Apply domain-validated field values to a draft before publication.
pub(crate) fn project_item(mut item: ListItem, fields: ItemFields, at: DateTime) -> ListItem {
    item.title = fields.title;
    item.description = fields.description;
    item.parent_id = fields.parent_id;
    item.status = fields.status;
    item.priority = fields.priority;
    item.assignee_id = fields.assignee_id;
    item.channel_id = fields.channel_id;
    item.due_date = fields.due_date;
    item.position = fields.position;
    item.completed_at = fields.completed_at;
    item.estimated_cost = fields.estimated_cost;
    item.updated_on = Some(at);
    item
}

pub(crate) enum SaveItem<'a> {
    New {
        creator: &'a str,
        folder: bool,
        id: Option<String>,
    },
    Existing(&'a str),
}

pub(crate) async fn save_item(
    scope: &WorkspaceScope,
    target: SaveItem<'_>,
    fields: ItemFields,
    now: DateTime,
) -> Result<ListItem> {
    let changes = ScopedChanges::default()
        .set(ListItem::title, fields.title)?
        .set(ListItem::description, fields.description)?
        .set(ListItem::parent_id, fields.parent_id)?
        .set(ListItem::status, fields.status)?
        .set(ListItem::priority, fields.priority)?
        .set(ListItem::assignee_id, fields.assignee_id)?
        .set(ListItem::channel_id, fields.channel_id)?
        .set(ListItem::due_date, fields.due_date)?
        .set(ListItem::position, fields.position)?
        .set(ListItem::completed_at, fields.completed_at)?
        .set(ListItem::estimated_cost, fields.estimated_cost)?
        .set(ListItem::updated_on, Some(now))?;
    match target {
        SaveItem::New {
            creator,
            folder,
            id,
        } => found(
            WorkspaceScope::create(
                scope,
                id.unwrap_or_else(|| Uuid::new_v4().to_string()),
                (),
                changes
                    .set(ListItem::creator_id, Some(creator.to_owned()))?
                    .set(ListItem::is_folder, folder)?
                    .set(ListItem::created_on, Some(now))?,
            )
            .await?,
        ),
        SaveItem::Existing(id) => {
            WorkspaceScope::update(scope, id.to_owned(), changes).await?;
            item(scope, id, Some(false)).await
        }
    }
}

/// Apply trash or restore to one member of a validated batch.
pub(crate) async fn set_trash(
    scope: &WorkspaceScope,
    id: &str,
    batch: Option<&str>,
    actor: Option<&str>,
    now: DateTime,
) -> Result<ListItem> {
    WorkspaceScope::update(
        scope,
        id.to_owned(),
        ScopedChanges::default()
            .set(ListItem::deleted_at, batch.map(|_| now))?
            .set(
                ListItem::deleted_by,
                actor.filter(|_| batch.is_some()).map(str::to_owned),
            )?
            .set(ListItem::trash_batch_id, batch.map(str::to_owned))?
            .set(ListItem::updated_on, Some(now))?,
    )
    .await?;
    item(scope, id, Some(batch.is_some())).await
}

/// Scoped collaborator IDs in deterministic order.
pub(crate) async fn collaborator_ids(scope: &WorkspaceScope, item: &str) -> Result<Vec<String>> {
    Ok(collaborators(scope, item)
        .get()
        .await?
        .into_iter()
        .map(|row| row.user_id)
        .collect())
}

fn collaborators(scope: &WorkspaceScope, item: &str) -> ScopedQuery<ListItemCollaborator> {
    scope
        .query::<ListItemCollaborator>()
        .filter(ListItemCollaborator::list_item_id.eq(item))
        .order_by(ListItemCollaborator::user_id.asc())
}

/// Replace a validated collaborator set under the workspace lock.
pub(crate) async fn replace_collaborators(
    scope: &WorkspaceScope,
    item: &str,
    ids: &[String],
) -> Result<()> {
    for old in collaborators(scope, item).get().await? {
        WorkspaceScope::delete::<ListItemCollaborator>(scope, old.id).await?;
    }
    for id in ids {
        found(
            WorkspaceScope::create(
                scope,
                Uuid::new_v4().to_string(),
                item.to_owned(),
                ScopedChanges::default().set(ListItemCollaborator::user_id, id.as_str())?,
            )
            .await?,
        )?;
    }
    Ok(())
}

pub(crate) async fn status(scope: &WorkspaceScope, id: &str) -> Result<ListStatus> {
    found(scope.find::<ListStatus>(id.to_owned()).await?)
}

pub(crate) async fn statuses(scope: &WorkspaceScope) -> Result<Vec<ListStatus>> {
    scope
        .query::<ListStatus>()
        .order_by(ListStatus::position.asc())
        .order_by(ListStatus::id.asc())
        .get()
        .await
}

pub(crate) async fn status_page(
    scope: &WorkspaceScope,
    page: PageRequest<i32, String>,
) -> Result<Page<ListStatus>> {
    page_by(
        scope.query::<ListStatus>(),
        page,
        ListStatus::position.expr(),
        ListStatus::id.expr(),
        false,
        |row| (Some(row.position), row.id.clone()),
    )
    .await
}

/// Mutable status values. Slugs are chosen once per workspace.
pub(crate) struct StatusFields {
    pub name: String,
    pub color: String,
    pub icon: String,
    pub is_done: bool,
    pub is_default: bool,
}

pub(crate) async fn insert_status(
    scope: &WorkspaceScope,
    fields: StatusFields,
    slug: &str,
    position: i32,
    now: DateTime,
) -> Result<ListStatus> {
    found(
        WorkspaceScope::create(
            scope,
            Uuid::new_v4().to_string(),
            (),
            status_changes(fields, now)?
                .set(ListStatus::slug, slug)?
                .set(ListStatus::position, position)?
                .set(ListStatus::created_on, Some(now))?,
        )
        .await?,
    )
}

pub(crate) async fn update_status(
    scope: &WorkspaceScope,
    id: &str,
    fields: StatusFields,
    now: DateTime,
) -> Result<ListStatus> {
    WorkspaceScope::update(scope, id.to_owned(), status_changes(fields, now)?).await?;
    status(scope, id).await
}

fn status_changes(fields: StatusFields, now: DateTime) -> Result<ScopedChanges<ListStatus>> {
    ScopedChanges::default()
        .set(ListStatus::name, fields.name)?
        .set(ListStatus::color, fields.color)?
        .set(ListStatus::icon, fields.icon)?
        .set(ListStatus::is_done, fields.is_done)?
        .set(ListStatus::is_default, fields.is_default)?
        .set(ListStatus::updated_on, Some(now))
}

pub(crate) async fn set_status_position(
    scope: &WorkspaceScope,
    id: &str,
    position: i32,
    now: DateTime,
) -> Result<()> {
    found(
        (WorkspaceScope::update(
            scope,
            id.to_owned(),
            ScopedChanges::default()
                .set(ListStatus::position, position)?
                .set(ListStatus::updated_on, Some(now))?,
        )
        .await?
            == 1)
            .then_some(()),
    )
}

pub(crate) async fn unset_default(scope: &WorkspaceScope, id: &str, now: DateTime) -> Result<()> {
    WorkspaceScope::update(
        scope,
        id.to_owned(),
        ScopedChanges::default()
            .set(ListStatus::is_default, false)?
            .set(ListStatus::updated_on, Some(now))?,
    )
    .await?;
    Ok(())
}

pub(crate) async fn remove_status(scope: &WorkspaceScope, id: &str) -> Result<()> {
    found((WorkspaceScope::delete::<ListStatus>(scope, id.to_owned()).await? == 1).then_some(()))
}

/// Move live and trashed references off a retired status. Completion updates
/// apply to task items. Project folders do not acquire a completion instant.
pub(crate) async fn change_status_references(
    scope: &WorkspaceScope,
    source: &str,
    replacement: &str,
    done: bool,
    now: DateTime,
) -> Result<()> {
    let items = scope
        .query::<ListItem>()
        .filter(ListItem::status.eq(source))
        .get()
        .await?;
    for row in items {
        let completed = if done && !row.is_folder {
            row.completed_at.or(Some(now))
        } else {
            None
        };
        WorkspaceScope::update(
            scope,
            row.id,
            ScopedChanges::default()
                .set(ListItem::status, replacement)?
                .set(ListItem::completed_at, completed)?
                .set(ListItem::updated_on, Some(now))?,
        )
        .await?;
    }
    Ok(())
}

pub(crate) async fn comment(
    scope: &WorkspaceScope,
    item: &str,
    id: &str,
) -> Result<ListItemComment> {
    found(
        scope
            .query::<ListItemComment>()
            .filter(ListItemComment::list_item_id.eq(item) & ListItemComment::id.eq(id))
            .first()
            .await?,
    )
}

pub(crate) async fn comment_page(
    scope: &WorkspaceScope,
    item: &str,
    page: PageRequest<DateTime, String>,
) -> Result<Page<ListItemComment>> {
    page_by(
        scope
            .query::<ListItemComment>()
            .filter(ListItemComment::list_item_id.eq(item)),
        page,
        ListItemComment::created_on.expr(),
        ListItemComment::id.expr(),
        false,
        |row| (row.created_on, row.id.clone()),
    )
    .await
}

pub(crate) async fn insert_comment(
    scope: &WorkspaceScope,
    item: &str,
    author: &str,
    content: String,
    reply: Option<String>,
    now: DateTime,
) -> Result<ListItemComment> {
    found(
        WorkspaceScope::create(
            scope,
            Uuid::new_v4().to_string(),
            item.to_owned(),
            ScopedChanges::default()
                .set(ListItemComment::author_id, author)?
                .set(ListItemComment::content, content)?
                .set(ListItemComment::parent_id, reply)?
                .set(ListItemComment::created_on, Some(now))?
                .set(ListItemComment::updated_on, Some(now))?,
        )
        .await?,
    )
}

pub(crate) async fn remove_comment(scope: &WorkspaceScope, item: &str, id: &str) -> Result<()> {
    comment(scope, item, id).await?;
    WorkspaceScope::delete::<ListItemComment>(scope, id.to_owned()).await?;
    Ok(())
}

pub(crate) async fn template(scope: &WorkspaceScope, id: &str) -> Result<ListTemplate> {
    found(scope.find::<ListTemplate>(id.to_owned()).await?)
}

pub(crate) async fn template_page(
    scope: &WorkspaceScope,
    active: bool,
    page: PageRequest<String, String>,
) -> Result<Page<ListTemplate>> {
    let mut query = scope.query::<ListTemplate>();
    if active {
        query = query.filter(ListTemplate::is_active.eq(true));
    }
    page_by(
        query,
        page,
        ListTemplate::name.expr(),
        ListTemplate::id.expr(),
        false,
        |row| (Some(row.name.clone()), row.id.clone()),
    )
    .await
}

/// A nullable template patch can clear existing defaults.
pub(crate) struct TemplateFields {
    pub name: String,
    pub description: Option<String>,
    pub default_title: String,
    pub default_description: Option<String>,
    pub default_priority: String,
    pub default_assignee_id: Option<String>,
    pub estimated_cost: Option<Decimal>,
    pub tags: Option<Value>,
    pub is_active: bool,
}

pub(crate) async fn save_template(
    scope: &WorkspaceScope,
    id: Option<&str>,
    creator: &str,
    fields: TemplateFields,
    now: DateTime,
) -> Result<ListTemplate> {
    let changes = ScopedChanges::default()
        .set(ListTemplate::name, fields.name)?
        .set(ListTemplate::description, fields.description)?
        .set(ListTemplate::default_title, fields.default_title)?
        .set(
            ListTemplate::default_description,
            fields.default_description,
        )?
        .set(ListTemplate::default_priority, fields.default_priority)?
        .set(
            ListTemplate::default_assignee_id,
            fields.default_assignee_id,
        )?
        .set(ListTemplate::estimated_cost, fields.estimated_cost)?
        .set(ListTemplate::tags, fields.tags)?
        .set(ListTemplate::is_active, fields.is_active)?
        .set(ListTemplate::updated_on, Some(now))?;
    if let Some(id) = id {
        WorkspaceScope::update(scope, id.to_owned(), changes).await?;
        template(scope, id).await
    } else {
        found(
            WorkspaceScope::create(
                scope,
                Uuid::new_v4().to_string(),
                (),
                changes
                    .set(ListTemplate::created_by_id, creator)?
                    .set(ListTemplate::created_on, Some(now))?,
            )
            .await?,
        )
    }
}

pub(crate) async fn remove_template(scope: &WorkspaceScope, id: &str) -> Result<()> {
    found((WorkspaceScope::delete::<ListTemplate>(scope, id.to_owned()).await? == 1).then_some(()))
}

pub(crate) async fn count_template_use(
    scope: &WorkspaceScope,
    template: &ListTemplate,
    now: DateTime,
) -> Result<()> {
    let count = template
        .usage_count
        .checked_add(1)
        .ok_or_else(|| laravel::Error::msg("Template usage limit reached."))?;
    WorkspaceScope::update(
        scope,
        template.id.clone(),
        ScopedChanges::default()
            .set(ListTemplate::usage_count, count)?
            .set(ListTemplate::updated_on, Some(now))?,
    )
    .await?;
    Ok(())
}

/// Routine channel IDs excluded from the list assignment directory.
pub(crate) async fn routine_channels(
    scope: &WorkspaceScope,
) -> Result<std::collections::BTreeSet<String>> {
    Ok(scope
        .query::<RoutineChannel>()
        .get()
        .await?
        .into_iter()
        .filter_map(|row| row.channel_id)
        .collect())
}

/// Fixture data shared with the PHP SPA browser suite.
pub(crate) async fn seed_list(scope: &WorkspaceScope, owner: &str, now: DateTime) -> Result<()> {
    let statuses = statuses(scope).await?;
    for (position, (name, slug, color, icon, done, default)) in [
        (
            "Backlog",
            "backlog",
            "neutral",
            "ph:circle-dashed",
            false,
            true,
        ),
        (
            "In Progress",
            "in_progress",
            "blue",
            "ph:circle-half",
            false,
            false,
        ),
        ("Done", "done", "green", "ph:check-circle", true, false),
    ]
    .into_iter()
    .enumerate()
    {
        if !statuses.iter().any(|status| status.slug == slug) {
            insert_status(
                scope,
                StatusFields {
                    name: name.into(),
                    color: color.into(),
                    icon: icon.into(),
                    is_done: done,
                    is_default: default,
                },
                slug,
                position as i32,
                now,
            )
            .await?;
        }
    }

    let fields = |title: &str, parent_id| ItemFields {
        title: title.into(),
        description: String::new(),
        parent_id,
        status: "backlog".into(),
        priority: "medium".into(),
        assignee_id: None,
        channel_id: None,
        due_date: None,
        position: 0,
        completed_at: None,
        estimated_cost: None,
    };
    let project = scope
        .query::<ListItem>()
        .filter(
            ListItem::title.eq("Office Move") & ListItem::is_folder.eq(true) & trash_state(false),
        )
        .first()
        .await?;
    let project = match project {
        Some(project) => project,
        None => {
            save_item(
                scope,
                SaveItem::New {
                    creator: owner,
                    folder: true,
                    id: None,
                },
                fields("Office Move", None),
                now,
            )
            .await?
        }
    };
    if !scope
        .query::<ListItem>()
        .filter(
            ListItem::title.eq("Book movers")
                & ListItem::parent_id.eq(project.id.as_str())
                & trash_state(false),
        )
        .exists()
        .await?
    {
        save_item(
            scope,
            SaveItem::New {
                creator: owner,
                folder: false,
                id: None,
            },
            fields("Book movers", Some(project.id)),
            now,
        )
        .await?;
    }
    Ok(())
}
