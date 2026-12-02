//! Workspace ownership declarations for lists persistence.

use laravel::numeric::Decimal;
use laravel::{
    model::{Column, model},
    str::Uuid,
    time::civil::{Date, DateTime},
};
use serde_json::Value;

use super::workspace_scope::{Direct, OwnedThrough, ScopedModel, Through, WorkspaceOwned};

pub(crate) mod repository;

/// Legacy project or list item. The associated workspace owns the whole tree.
#[model(table = "list_items")]
pub struct ListItem {
    pub id: String,
    pub workspace_id: Uuid,
    pub title: String,
    pub description: String,
    pub status: String,
    pub assignee_id: Option<String>,
    pub priority: String,
    pub estimated_cost: Option<Decimal>,
    pub channel_id: Option<String>,
    pub position: i32,
    pub completed_at: Option<DateTime>,
    #[column("created_at")]
    pub created_on: Option<DateTime>,
    #[column("updated_at")]
    pub updated_on: Option<DateTime>,
    pub creator_id: Option<String>,
    pub parent_id: Option<String>,
    pub is_folder: bool,
    pub due_date: Option<Date>,
    pub deleted_at: Option<DateTime>,
    pub deleted_by: Option<String>,
    pub trash_batch_id: Option<String>,
}

impl ScopedModel for ListItem {
    type Owner = Direct;
}

impl WorkspaceOwned for ListItem {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Conversation entry owned through its list item.
#[model(table = "list_item_comments")]
pub struct ListItemComment {
    pub id: String,
    pub list_item_id: String,
    pub author_id: String,
    pub content: String,
    pub parent_id: Option<String>,
    #[column("created_at")]
    pub created_on: Option<DateTime>,
    #[column("updated_at")]
    pub updated_on: Option<DateTime>,
}

impl ScopedModel for ListItemComment {
    type Owner = Through<ListItem>;
}

impl OwnedThrough<ListItem> for ListItemComment {
    const PARENT_KEY: Column<Self, String> = Self::list_item_id;
}

/// A collaborator reference bounded by the owning list item.
#[model(table = "list_item_collaborators")]
pub struct ListItemCollaborator {
    pub id: String,
    pub list_item_id: String,
    pub user_id: String,
}

impl ScopedModel for ListItemCollaborator {
    type Owner = Through<ListItem>;
}

impl OwnedThrough<ListItem> for ListItemCollaborator {
    const PARENT_KEY: Column<Self, String> = Self::list_item_id;
}

/// Workspace-wide list workflow status.
#[model(table = "list_statuses")]
pub struct ListStatus {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
    pub slug: String,
    pub color: String,
    pub icon: String,
    pub is_done: bool,
    pub is_default: bool,
    pub position: i32,
    #[column("created_at")]
    pub created_on: Option<DateTime>,
    #[column("updated_at")]
    pub updated_on: Option<DateTime>,
}

impl ScopedModel for ListStatus {
    type Owner = Direct;
}

impl WorkspaceOwned for ListStatus {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Workspace-wide template for new list items.
#[model(table = "list_templates")]
pub struct ListTemplate {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub default_title: String,
    pub default_description: Option<String>,
    pub default_priority: String,
    pub default_assignee_id: Option<String>,
    pub estimated_cost: Option<Decimal>,
    pub tags: Option<Value>,
    pub created_by_id: String,
    pub is_active: bool,
    pub usage_count: i32,
    #[column("created_at")]
    pub created_on: Option<DateTime>,
    #[column("updated_at")]
    pub updated_on: Option<DateTime>,
}

impl ScopedModel for ListTemplate {
    type Owner = Direct;
}

impl WorkspaceOwned for ListTemplate {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Channel display fields. Membership facts use the shared channel loader.
#[model(table = "channels")]
pub(crate) struct ListChannel {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
    #[column("type")]
    pub kind: String,
}

impl ScopedModel for ListChannel {
    type Owner = Direct;
}

impl WorkspaceOwned for ListChannel {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Routine channels stay out of the assignment directory.
#[model(table = "routines")]
struct RoutineChannel {
    id: String,
    workspace_id: Uuid,
    channel_id: Option<String>,
}

impl ScopedModel for RoutineChannel {
    type Owner = Direct;
}

impl WorkspaceOwned for RoutineChannel {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}
