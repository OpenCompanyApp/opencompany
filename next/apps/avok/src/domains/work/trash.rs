//! Govern reversible deletion through the same Work cards and receipts as purge.
//! The proposal binds an exact live selection and never borrows the reviewer's access.

use std::collections::BTreeMap;

use laravel::{
    Result,
    http::StatusCode,
    str::Uuid,
    time::{Timestamp, civil::DateTime, tz::TimeZone},
};
use opencompany_authz::{
    Effect,
    policy::{ActionClass, preset_gate},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{WorkAccess, approvals, conflict, purge};
use crate::{
    domains::{
        docs::Documents,
        events::EventLog,
        files, routines,
        tables_lists::{Editor, items, rows, schema},
    },
    http::auth::{AuthorizedWorkspace, Principal},
    models::{
        lists::repository as lists,
        runtime::RuntimeApproval,
        tables::repository as tables,
        work::{approvals as repository, replay_response},
        workspace_scope::WorkspaceScope,
    },
};

/// Resource families covered by the shared DELETE proposal contract.
#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Area {
    Documents,
    Files,
    Tables,
    TableRows,
    ListItems,
    Routines,
}

impl Area {
    fn resource(self) -> &'static str {
        match self {
            Self::Documents => "document",
            Self::Files => "file",
            Self::Tables => "table",
            Self::TableRows => "table_row",
            Self::ListItems => "list_item",
            Self::Routines => "routine",
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Documents => "documents",
            Self::Files => "files",
            Self::Tables | Self::TableRows => "tables",
            Self::ListItems => "list-items",
            Self::Routines => "routines",
        }
    }
}

/// Persisted selection and safe review metadata shared with the PHP proposal.
#[derive(Deserialize, Serialize)]
pub(crate) struct TrashTarget {
    area: Area,
    item_id: String,
    table_id: Option<Uuid>,
    item_name: String,
    item_count: usize,
    location: Option<String>,
    selection_hash: String,
    #[serde(default)]
    document_ids: Vec<String>,
    on_behalf_of_user_id: Option<String>,
}

impl TrashTarget {
    /// Decode only reviewed, server-issued trash contexts.
    pub(crate) fn from_approval(row: &RuntimeApproval) -> Option<Self> {
        (row.kind == "trash").then_some(())?;
        serde_json::from_value(row.tool_execution_context.clone()?).ok()
    }

    /// The public representation excludes the selection binding and private IDs.
    pub(crate) fn preview(&self) -> Value {
        json!({
            "area": self.area, "item_id": self.item_id, "item_count": self.item_count,
            "item_name": approvals::redact(&self.item_name),
            "location": self.location.as_deref().map(approvals::redact),
        })
    }
}

/// Identify a live resource, with the parent required for a table row.
pub(crate) struct Target<'a> {
    pub area: Area,
    pub id: &'a str,
    pub table: Option<Uuid>,
}

impl Target<'_> {
    fn operation(&self) -> String {
        match self.table {
            Some(table) => format!("DELETE /tables/{table}/rows/{}", self.id),
            None => format!("DELETE /{}/{}", self.area.path(), self.id),
        }
    }

    /// Inspect live topology and policy under the workspace transition lock.
    async fn select(
        &self,
        workspace: &AuthorizedWorkspace,
        actor: &str,
    ) -> Result<(TrashTarget, Vec<String>)> {
        let scope = workspace.scope();
        let mut children = BTreeMap::new();
        let (name, location, parent, updated_at) = match self.area {
            Area::Documents => {
                let (selection, location) = Documents::for_human(workspace, actor)
                    .trash_selection(self.id)
                    .await?;
                let (root, descendants) =
                    selection.split_first().ok_or_else(|| laravel::abort(404))?;
                children.extend(
                    descendants
                        .iter()
                        .map(|row| (row.id.clone(), row.parent_id.clone())),
                );
                (
                    root.title.clone(),
                    location,
                    root.parent_id.clone(),
                    civil(root.updated_at),
                )
            }
            Area::Files => {
                scope.serialize_workspace("files").await?;
                let root = files::item(scope, self.id, None).await?;
                let location = match root.parent_id.as_deref() {
                    Some(parent) => Some(files::item(scope, parent, Some(true)).await?.name),
                    None => None,
                };
                let metadata = (
                    root.name.clone(),
                    location,
                    root.parent_id.clone(),
                    civil(root.updated_at),
                );
                children.extend(
                    files::trash::live_tree(scope, root)
                        .await?
                        .into_iter()
                        .filter(|file| file.id != self.id)
                        .map(|file| (file.id, file.parent_id)),
                );
                metadata
            }
            Area::Tables => {
                let row = tables::lock_table_state(scope, parse_id(self.id)?, false).await?;
                (row.name, None, None, row.updated_on)
            }
            Area::TableRows => {
                let table = self.table.ok_or_else(|| laravel::abort(404))?;
                let parent = tables::lock_table_state(scope, table, false).await?;
                let row = tables::row(scope, table, parse_id(self.id)?, false).await?;
                (
                    format!("Row {}", row.id),
                    Some(parent.name),
                    None,
                    row.updated_on,
                )
            }
            Area::ListItems => {
                let root = lists::item(scope, self.id, Some(false)).await?;
                let location = match root.parent_id.as_deref() {
                    Some(id) => Some(lists::item(scope, id, Some(false)).await?.title),
                    None => None,
                };
                for id in items::tree(scope, &root, true)
                    .await?
                    .into_iter()
                    .filter(|id| id != self.id)
                {
                    children.insert(
                        id.clone(),
                        lists::item(scope, &id, Some(false)).await?.parent_id,
                    );
                }
                (root.title, location, root.parent_id, root.updated_on)
            }
            Area::Routines => {
                let row = routines::locked(scope, self.id, false).await?;
                routines::editable(&row)?;
                (row.name, None, None, civil(row.updated_at))
            }
        };
        let ids: Vec<_> = std::iter::once(self.id.to_owned())
            .chain(children.keys().cloned())
            .collect();
        let updated_at = updated_at.map(|at| at.to_string().replace('T', " "));
        // Match PHP's selection binding so either backend can validate a card
        // after cutover or rollback. PHP encodes an empty child map as [].
        let children = if children.is_empty() {
            json!([])
        } else {
            json!(children)
        };
        let selection = json!([
            self.area, self.id, self.table, name, location, parent, updated_at, children
        ]);
        let selection_hash = php_selection_hash(&selection)?;
        Ok((
            TrashTarget {
                area: self.area,
                item_id: self.id.to_owned(),
                table_id: self.table,
                item_name: name,
                item_count: ids.len(),
                location,
                selection_hash,
                document_ids: if self.area == Area::Documents {
                    ids.clone()
                } else {
                    Vec::new()
                },
                on_behalf_of_user_id: None,
            },
            ids,
        ))
    }

    /// Dispatch to the original primitive's transactional writer. The caller
    /// already authorized and locked the exact selection.
    async fn apply(&self, workspace: &AuthorizedWorkspace, actor: &str) -> Result<()> {
        let scope = workspace.scope();
        let log = laravel::resolve::<EventLog>().await?;
        let editor = Editor::human(workspace, actor, &log);
        match self.area {
            Area::Documents => Documents::for_human(workspace, actor).trash(self.id).await,
            Area::Files => files::trash::move_to_trash(scope, &log, actor, self.id).await,
            Area::Tables => {
                schema::table_trash(
                    &editor,
                    parse_id(self.id)?,
                    schema::TrashOperation::ApprovedDelete,
                )
                .await
            }
            Area::TableRows => {
                rows::trash_row(
                    &editor,
                    self.table.ok_or_else(|| laravel::abort(404))?,
                    parse_id(self.id)?,
                    None,
                )
                .await
            }
            Area::ListItems => items::trash_item(&editor, self.id).await,
            Area::Routines => {
                routines::mutate_trash(
                    scope,
                    actor,
                    workspace.facts().workspace.preset,
                    self.id,
                    routines::TrashAction::ApprovedDelete,
                )
                .await
            }
        }
    }
}

/// PHP uses its default JSON escaping before computing the selection hash.
fn php_selection_hash(selection: &Value) -> Result<String> {
    use std::fmt::Write as _;
    let mut serialized = String::new();
    for ch in serde_json::to_string(selection)?.chars() {
        match ch {
            '/' => serialized.push_str("\\/"),
            ch if ch.is_ascii() => serialized.push(ch),
            ch => {
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    write!(&mut serialized, "\\u{unit:04x}")?;
                }
            }
        }
    }
    Ok(hex::encode(Sha256::digest(serialized)))
}

fn civil(at: Option<Timestamp>) -> Option<DateTime> {
    at.map(|at| TimeZone::UTC.to_datetime(at))
}

fn parse_id(id: &str) -> Result<Uuid> {
    id.parse().map_err(|_| laravel::abort(404))
}

/// Resolve the target and coalesce the same actor's active logical proposal.
/// An optional key preserves the original 202 or 204 after the target moves.
pub(crate) async fn request(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    target: Target<'_>,
    key: Option<&str>,
) -> Result<(u16, Value)> {
    let scope = workspace.scope();
    let operation = || -> futures_util::future::BoxFuture<'_, Result<(u16, Value)>> {
        Box::pin(async {
            let workspace = purge::current_writer(scope, principal.id()).await?;
            let access = WorkAccess::new(&workspace, principal);
            let (selection, affected) = target.select(&workspace, principal.id()).await?;
            let preset = workspace.facts().workspace.preset;
            if preset_gate(ActionClass::Delete, preset) == Effect::Allow {
                target.apply(&workspace, principal.id()).await?;
                expire_overlapping(
                    scope,
                    &workspace,
                    principal.id(),
                    target.area,
                    &affected,
                    None,
                )
                .await?;
                return Ok((204, Value::Null));
            }
            let existing = repository::trash_proposals(scope, None, true)
                .await?
                .into_iter()
                .find(|row| {
                    row.requester_id == principal.id()
                        && TrashTarget::from_approval(row).is_some_and(|prior| {
                            prior.selection_hash == selection.selection_hash
                                && prior.on_behalf_of_user_id.is_none()
                        })
                });
            let row = match existing {
                Some(row) => row,
                None => {
                    let row = repository::insert_pending(
                        scope,
                        principal.id(),
                        &selection.item_name,
                        serde_json::to_value(&selection)?,
                        ActionClass::Delete,
                        preset,
                    )
                    .await?;
                    approvals::emit(&access, &row, "created").await?;
                    row
                }
            };
            purge::pending_response(&access, row).await
        })
    };
    let outcome = if let Some(key) = key {
        replay_response(
            scope,
            principal.id(),
            &target.operation(),
            key,
            &Value::Null,
            operation,
        )
        .await?
    } else {
        scope.serialize(async || operation().await).await?
    };
    if target.area == Area::Documents && outcome.0 == 202 {
        let id = outcome.1["approval"]["id"]
            .as_str()
            .ok_or_else(|| laravel::abort(404))?;
        approvals::visible(&WorkAccess::new(workspace, principal), id).await?;
    }
    Ok(outcome)
}

/// Reauthorize both stored identities and consume the same live selection.
/// A changed or restored lifecycle needs a fresh proposal.
pub(super) async fn apply_approved(scope: &WorkspaceScope, row: &RuntimeApproval) -> Result<()> {
    let stale = || conflict("This proposal no longer matches the live trash selection.");
    let original = TrashTarget::from_approval(row).ok_or_else(stale)?;
    let target = Target {
        area: original.area,
        id: &original.item_id,
        table: original.table_id,
    };
    let workspace = purge::current_writer(scope, &row.requester_id).await?;
    let (fresh, affected) =
        target
            .select(&workspace, &row.requester_id)
            .await
            .map_err(|error| {
                if error.status() == StatusCode::NOT_FOUND {
                    stale()
                } else {
                    error
                }
            })?;
    if fresh.selection_hash != original.selection_hash {
        return Err(stale());
    }
    if let Some(human) = original.on_behalf_of_user_id.as_deref() {
        let represented = purge::current_writer(scope, human).await?;
        if original.area == Area::Documents {
            Documents::for_human(&represented, human)
                .trash_selection(target.id)
                .await?;
        }
    }
    target.apply(&workspace, &row.requester_id).await?;
    purge::record_transition(
        scope,
        target.area.resource(),
        target.id,
        Some(&row.requester_id),
        original.on_behalf_of_user_id.as_deref(),
        Some(&row.id),
        "moved_to_trash",
    )
    .await?;
    expire_overlapping(
        scope,
        &workspace,
        &row.requester_id,
        target.area,
        &affected,
        Some(&row.id),
    )
    .await?;
    Ok(())
}

/// Close competing proposals before a later restore can reuse the same IDs.
async fn expire_overlapping(
    scope: &WorkspaceScope,
    workspace: &AuthorizedWorkspace,
    actor: &str,
    area: Area,
    ids: &[String],
    except: Option<&str>,
) -> Result<()> {
    for mut row in repository::trash_proposals(scope, None, true).await? {
        if except != Some(row.id.as_str())
            && TrashTarget::from_approval(&row)
                .is_some_and(|target| target.area == area && ids.contains(&target.item_id))
        {
            repository::expire(scope, &mut row).await?;
            approvals::emit_for_human(workspace, actor, &row, "expired").await?;
        }
    }
    Ok(())
}

/// A private document proposal inherits the sharing rules of every affected record.
pub(crate) async fn require_visible(
    workspace: &AuthorizedWorkspace,
    actor: &str,
    row: &RuntimeApproval,
) -> Result<()> {
    if row.kind != "trash" {
        return Ok(());
    }
    let target = TrashTarget::from_approval(row).ok_or_else(|| laravel::abort(404))?;
    if target.area == Area::Documents {
        Documents::for_human(workspace, actor)
            .require_trash_visibility(&target.document_ids)
            .await?;
    }
    Ok(())
}

/// Determine concealed proposals before Work filters, counts and pagination.
pub(crate) async fn hidden(workspace: &AuthorizedWorkspace, actor: &str) -> Result<Vec<String>> {
    let mut hidden = Vec::new();
    for row in repository::trash_proposals(workspace.scope(), Some("documents"), false).await? {
        if let Err(error) = require_visible(workspace, actor, &row).await {
            if !matches!(
                error.status(),
                StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
            ) {
                return Err(error);
            }
            hidden.push(row.id);
        }
    }
    Ok(hidden)
}
