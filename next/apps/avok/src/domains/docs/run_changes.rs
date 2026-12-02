//! Reversible change records for document operations published by the shell.
//! Each record guards the affected subtree and carries the root's editable
//! fields. Work owns the human authorization and record stamping.

use std::collections::BTreeMap;

use laravel::{Result, str::Uuid};
use serde::{Deserialize, Serialize};

use super::{Documents, Edit, Format, Save, Tree, docs, new_token, version_token};
use crate::{
    domains::tables_lists::now,
    models::changes::{ChangeRecord, repository as changes},
};

/// Versioned independently of the PHP-compatible document history.
pub(crate) const SUBJECT: &str = r"OpenCompany\Vfs\Document";

/// One persisted before/after image. Descendants need revision guards rather
/// than duplicate bodies, since trash and moves preserve their content.
#[derive(Deserialize, Serialize)]
pub(super) struct Snapshot {
    title: String,
    content: String,
    format: String,
    parent: Option<String>,
    trashed: bool,
    recursive: bool,
    trash_batch: Option<String>,
    revisions: BTreeMap<String, String>,
}

/// Ties an inverse written in this request to its equivalent historical
/// revision. New tokens are still assigned to every inverse to avoid ABA.
#[derive(Default)]
pub(crate) struct InverseChain(BTreeMap<String, (String, String)>);

impl Documents {
    /// Capture the policy-visible footprint while holding the workspace lock.
    pub(super) async fn shell_snapshot(&self, id: &str, recursive: bool) -> Result<Snapshot> {
        let tree = Tree::scoped(&self.scope).await?;
        let root = tree.find(id, None)?;
        self.authorize(&tree, root, "document.read")?;
        let root_row = docs::document(&self.scope, id).await?;
        let mut revisions = BTreeMap::from([(id.to_owned(), version_token(&root_row))]);
        let trashed = root.deleted_at.is_some();
        if recursive && root.is_folder {
            for child in tree.descendants(root, |child| {
                child.deleted_at.is_some() == trashed
                    && (!trashed
                        || root.trash_batch_id.is_some()
                            && root.trash_batch_id == child.trash_batch_id)
            }) {
                self.authorize(&tree, child, "document.read")?;
                let revision = match &child.content_token {
                    Some(revision) => revision.clone(),
                    None => version_token(&docs::document(&self.scope, &child.id).await?),
                };
                revisions.insert(child.id.clone(), revision);
            }
        }
        Ok(Snapshot {
            title: root_row.title,
            content: root_row.content,
            format: root_row.content_format,
            parent: root_row.parent_id,
            trashed,
            recursive,
            trash_batch: root_row.trash_batch_id,
            revisions,
        })
    }

    /// Append the operation's inverse data to the same commit as the document.
    pub(super) async fn record_shell_change(
        &self,
        id: String,
        operation: &'static str,
        before: Option<Snapshot>,
    ) -> Result<()> {
        let Some((run, _)) = self.run else {
            return Ok(());
        };
        let recursive = before.as_ref().is_none_or(|snapshot| snapshot.recursive);
        let after = self.shell_snapshot(&id, recursive).await?;
        changes::record(
            &self.scope,
            changes::Change {
                run,
                agent: &self.actor,
                subject_type: SUBJECT,
                subject_id: id,
                operation,
                before: before.map(serde_json::to_value).transpose()?,
                after: Some(serde_json::to_value(after)?),
                at: now(),
            },
        )
        .await
    }

    /// Apply a shell inverse against its exact current footprint. The Work
    /// coordinator holds the workspace mutation lock until stamping.
    pub(crate) async fn undo_shell_change(
        &self,
        record: &ChangeRecord,
        chain: &mut InverseChain,
    ) -> Result<bool> {
        let id = record.subject_id.as_str();
        let Some(after) = decode(record.after.as_ref()) else {
            return Ok(false);
        };
        let before = decode(record.before.as_ref());
        let current = self.shell_snapshot(id, after.recursive).await?;
        if !matches_snapshot(&after, &current, chain) {
            return Ok(false);
        }

        match (record.operation.as_str(), before.as_ref()) {
            ("created", None) if current.revisions.len() == 1 => self.trash(id).await?,
            ("updated", Some(before)) => {
                let format = if before.format == current.format {
                    None
                } else {
                    match before.format.as_str() {
                        "markdown" => Some(Format::Markdown),
                        "html" => Some(Format::Html),
                        _ => return Ok(false),
                    }
                };
                let edit = Edit {
                    title: Some(before.title.clone()),
                    content: Some(Some(before.content.clone())),
                    content_format: format,
                    parent_id: Some(before.parent.clone()),
                    ..Default::default()
                };
                if !matches!(
                    self.edit(id, edit, current.revisions.get(id).map(String::as_str))
                        .await?,
                    Save::Saved(_)
                ) {
                    return Ok(false);
                }
            }
            ("deleted", Some(_)) => {
                self.restore(id).await?;
            }
            ("restored", Some(before)) if before.revisions.keys().eq(current.revisions.keys()) => {
                let revision = new_token();
                let batch = before
                    .trash_batch
                    .clone()
                    .unwrap_or_else(|| Uuid::new_v4().to_string());
                self.change_trash_at(id, false, Some((&revision, &batch)))
                    .await?;
            }
            _ => return Ok(false),
        }
        if let Some(before) = before {
            let inverse = self.shell_snapshot(id, before.recursive).await?;
            for (id, historical) in before.revisions {
                if let Some(actual) = inverse.revisions.get(&id) {
                    chain.0.insert(id, (historical, actual.clone()));
                }
            }
        }
        Ok(true)
    }
}

fn decode(value: Option<&serde_json::Value>) -> Option<Snapshot> {
    serde_json::from_value(value?.clone()).ok()
}

fn matches_snapshot(expected: &Snapshot, current: &Snapshot, chain: &InverseChain) -> bool {
    expected.title == current.title
        && expected.content == current.content
        && expected.format == current.format
        && expected.parent == current.parent
        && expected.trashed == current.trashed
        && expected.trash_batch == current.trash_batch
        && expected.revisions.len() == current.revisions.len()
        && expected.revisions.iter().all(|(id, revision)| {
            current.revisions.get(id).is_some_and(|actual| {
                actual == revision
                    || chain
                        .0
                        .get(id)
                        .is_some_and(|(previous, undo)| previous == revision && undo == actual)
            })
        })
}
