//! Workspace Files mount. Grant checks apply to paths, ID aliases, projected
//! sheet reads and SQL discovery before storage is opened.

mod drafts;

pub(super) use drafts::{Drafts, PreparedFiles};

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use opencompany_authz::facts::Permission;
use opencompany_extract::{DocumentKind, Extraction, Extractor, Output};
use serde_json::json;
use vfs_shell::{Content, Entry, FileKind, ShellError};

use crate::{
    config::{files::FileSettings, vfs::Settings},
    domains::files::{self, projections},
    models::{
        agents,
        files::{WorkspaceFile, directory_after, sibling},
    },
};

use super::{
    Binding,
    file_worker::{self, InputKind},
    mounts::{
        Changed, Mount, Write, WriteMode, content, domain_error, entry, not_found, not_readable,
        not_writable,
    },
    tables,
};

const ROOT: &str = "/files";
const ALIASES: &str = "/files/by-id";
const PAGE: u64 = 128;
const SCANS: usize = 10_000;

/// The workspace Files store is the sole source of persisted bytes. Existing
/// attachments cannot be addressed through this mount.
pub(super) struct FilesMount;

/// Reload every request and again at publication under the Files lock.
struct Access<'a, 'binding> {
    actor: &'a Binding<'binding>,
    grants: BTreeMap<String, bool>,
    home: Option<String>,
}

impl<'a, 'binding> Access<'a, 'binding> {
    async fn for_actor(actor: &'a Binding<'binding>, path: &str) -> Result<Self, ShellError> {
        tables::workspace(actor, path).await?;
        let grants = agents::grants::grants(actor.scope(), actor.agent)
            .await
            .map_err(|error| domain_error(path, error))?
            .into_iter()
            .filter(|rule| rule.scope_type == "file_folder")
            .map(|rule| {
                let effect = rule.rule();
                (
                    rule.scope_key,
                    effect.permission == Permission::Allow && !effect.requires_approval,
                )
            })
            .collect::<BTreeMap<_, _>>();
        // A same-name agent cannot inherit another agent's private home.
        let agent = agents::find_agent(actor.scope(), actor.agent)
            .await
            .map_err(|error| domain_error(path, error))?
            .ok_or_else(|| not_found(path))?;
        let slug = super::mounts::slug(&agent.name);
        let home = files::resolve_path(actor.scope(), &["agents", &slug])
            .await
            .ok()
            .filter(|row| row.is_folder && row.owner_id == actor.agent)
            .map(|row| row.id);
        Ok(Self {
            actor,
            grants,
            home,
        })
    }

    fn root(&self) -> bool {
        self.grants.get("*") == Some(&true)
    }

    /// Check every live ancestor, including for canonical by-ID aliases.
    async fn allows(&self, mut row: WorkspaceFile, path: &str) -> Result<bool, ShellError> {
        if self.grants.get("*") == Some(&false) {
            return Ok(false);
        }
        let mut allowed = self.root();
        let mut seen = BTreeSet::new();
        loop {
            if seen.len() == 128 || !seen.insert(row.id.clone()) {
                return Ok(false);
            }
            if row.is_folder {
                match self.grants.get(&row.id) {
                    Some(false) => return Ok(false),
                    Some(true) => allowed = true,
                    None => allowed |= self.home.as_ref() == Some(&row.id),
                }
            }
            let Some(parent) = row.parent_id.as_deref() else {
                return Ok(allowed);
            };
            row = match files::item(self.actor.scope(), parent, Some(true)).await {
                Ok(row) => row,
                Err(error) if error.status().as_u16() == 404 => return Ok(false),
                Err(error) => return Err(domain_error(path, error)),
            };
        }
    }

    /// Resolve by-ID anchors or friendly paths before the final policy check.
    async fn resolve(&self, relative: &str, path: &str) -> Result<WorkspaceFile, ShellError> {
        let row = self.resolve_unchecked(relative, path).await?;
        if self.allows(row.clone(), path).await? {
            Ok(row)
        } else {
            Err(denied(path))
        }
    }

    async fn resolve_unchecked(
        &self,
        relative: &str,
        path: &str,
    ) -> Result<WorkspaceFile, ShellError> {
        let scope = self.actor.scope();
        let mut segments = relative.split('/');
        if segments.next() != Some("by-id") {
            return files::resolve_path(scope, &relative.split('/').collect::<Vec<_>>())
                .await
                .map_err(|error| domain_error(path, error));
        }
        let id = segments.next().ok_or_else(|| not_found(path))?;
        let mut row = files::item(scope, id, None)
            .await
            .map_err(|error| domain_error(path, error))?;
        for name in segments {
            if !row.is_folder {
                return Err(not_found(path));
            }
            row = sibling(scope, Some(&row.id), name)
                .await
                .map_err(|error| domain_error(path, error))?
                .ok_or_else(|| not_found(path))?;
        }
        Ok(row)
    }

    /// Grants to nested directories can be reached even with no grant on
    /// the parents. Denied or deleted anchors remain invisible.
    async fn anchors(&self, path: &str) -> Result<Vec<WorkspaceFile>, ShellError> {
        let mut ids = self
            .grants
            .iter()
            .filter(|(id, allow)| **allow && *id != "*")
            .map(|(id, _)| id.as_str())
            .collect::<BTreeSet<_>>();
        ids.extend(self.home.as_deref());
        let mut rows = Vec::new();
        for id in ids {
            let row = match files::item(self.actor.scope(), id, Some(true)).await {
                Ok(row) => row,
                Err(error) if error.status().as_u16() == 404 => continue,
                Err(error) => return Err(domain_error(path, error)),
            };
            if self.allows(row.clone(), path).await? {
                rows.push(row);
            }
        }
        Ok(rows)
    }

    /// Bound both selected and skipped rows without allocating a folder at once.
    async fn children(
        &self,
        parent: Option<&str>,
        path: &str,
        scan: &mut usize,
        limit: usize,
    ) -> Result<Vec<WorkspaceFile>, ShellError> {
        let mut after = None;
        let mut visible = Vec::new();
        while visible.len() < limit {
            let rows = directory_after(self.actor.scope(), parent, after.as_deref(), PAGE)
                .await
                .map_err(|error| domain_error(path, error))?;
            if rows.is_empty() {
                break;
            }
            after = rows.last().map(|row| row.id.clone());
            for row in rows {
                *scan = scan.checked_sub(1).ok_or_else(scan_limit)?;
                if reachable_name(&row.name) && self.allows(row.clone(), path).await? {
                    visible.push(row);
                    if visible.len() == limit {
                        break;
                    }
                }
            }
        }
        Ok(visible)
    }
}

/// SQL receives authorized metadata; bytes are fetched separately under the
/// SQL transport budget. Canonical IDs deduplicate nested anchors.
pub(super) async fn tabular(
    actor: &Binding<'_>,
    limit: usize,
) -> Result<Vec<(WorkspaceFile, InputKind)>, ShellError> {
    let access = Access::for_actor(actor, ROOT).await?;
    let mut pending = if access.root() {
        vec![None]
    } else {
        access
            .anchors(ROOT)
            .await?
            .into_iter()
            .map(|row| Some(row.id))
            .collect()
    };
    let mut seen = BTreeSet::new();
    let mut scan = SCANS;
    let mut relations = Vec::new();
    while let Some(parent) = pending.pop() {
        if !seen.insert(parent.clone()) {
            continue;
        }
        for row in access
            .children(parent.as_deref(), ROOT, &mut scan, SCANS + 1)
            .await?
        {
            if row.is_folder {
                pending.push(Some(row.id));
            } else if let Some(kind) = sql_kind(&row.name) {
                relations.push((row, kind));
                if relations.len() >= limit {
                    return Ok(relations);
                }
            }
        }
    }
    let staged = actor
        .file_drafts
        .lock()
        .await
        .new_files(actor.scope().id(), actor.agent);
    for row in staged {
        if let Some(kind) = sql_kind(&row.name)
            && access.allows(row.clone(), ROOT).await?
        {
            relations.push((row, kind));
            if relations.len() >= limit {
                break;
            }
        }
    }
    Ok(relations)
}

fn sql_kind(name: &str) -> Option<InputKind> {
    match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "csv" => Some(InputKind::Csv),
        "json" | "ndjson" | "jsonl" => Some(InputKind::Json),
        "xlsx" => Some(InputKind::Xlsx),
        "parquet" => Some(InputKind::Parquet),
        _ => None,
    }
}

fn reachable_name(name: &str) -> bool {
    !matches!(name, "." | "..") && !name.is_empty() && !name.contains(['/', '\0'])
}

pub(super) fn canonical(id: &str) -> String {
    format!("{ALIASES}/{id}")
}

fn file_entry(path: &str, row: &WorkspaceFile) -> Entry {
    let kind = if row.is_folder {
        FileKind::Directory
    } else {
        FileKind::File
    };
    let mut item = entry(path, kind);
    item.canonical_path = Some(canonical(&row.id));
    item.size = row.size.and_then(|size| usize::try_from(size).ok());
    item.version = Some(version(row));
    item.metadata
        .insert("backend_type".into(), json!("workspace_file"));
    item.metadata.insert("backend_id".into(), json!(row.id));
    if sql_kind(&row.name).is_some() && !row.is_folder {
        let relation = opencompany_sql::table_name_for_path(&canonical(&row.id));
        item.metadata.insert("sql_name".into(), json!(relation));
    }
    item
}

/// Include the physical object and metadata version, so even a same-byte
/// replacement or a moved folder cannot silently change a captured base.
fn version(row: &WorkspaceFile) -> String {
    // A draft has bytes and a hash but no storage key until publication.
    if !row.is_folder
        && row.storage_path.is_none()
        && let Some(hash) = &row.content_hash
    {
        return hash.clone();
    }
    files::content_hash(
        json!([
            row.id,
            row.parent_id,
            row.name,
            row.updated_at,
            row.storage_path,
            row.content_hash
        ])
        .to_string(),
    )
}

fn denied(path: &str) -> ShellError {
    ShellError::new(
        "permission_denied",
        "VFS file-folder access denied.",
        json!({"path": path}),
    )
}

fn scan_limit() -> ShellError {
    ShellError::new(
        "file_scan_limit",
        "Files exceeded the bounded scan.",
        json!({}),
    )
}

pub(super) fn storage_error(path: &str, error: laravel::Error) -> ShellError {
    if error.status().as_u16() == 413 {
        ShellError::new(
            "file_too_large",
            "File exceeds the VFS content limit.",
            json!({"path": path}),
        )
    } else {
        domain_error(path, error)
    }
}

fn kind(name: &str) -> Option<DocumentKind> {
    DocumentKind::from_path(std::path::Path::new(name))
}

fn sheets(name: &str) -> bool {
    matches!(
        kind(name),
        Some(DocumentKind::Xlsx | DocumentKind::Xls | DocumentKind::Xlsb | DocumentKind::Ods)
    )
}

/// Use the same lease and sandbox as SQL and render. Cache writes are derived
/// data and do not enter the overlay or change the original file version.
async fn project(
    actor: &Binding<'_>,
    path: &str,
    bytes: Vec<u8>,
    kind: DocumentKind,
    settings: Settings,
) -> Result<Extraction, ShellError> {
    if bytes.len() as u64 > settings.process.max_input_bytes {
        return Err(storage_error(path, laravel::abort(413)));
    }
    let key = projections::key(actor.scope().id(), &bytes, kind);
    if let Some(report) = projections::get(&key).await {
        return Ok(report);
    }
    let report = file_worker::worker(move || {
        file_worker::sandbox(&settings)?;
        Extractor::new(settings.worker)
            .extract(&bytes, kind, &settings.process)
            .map_err(|error| match error {
                opencompany_extract::ExtractError::Sandbox(error) => {
                    file_worker::sandbox_error(error)
                }
                error if error.is_budget() => {
                    ShellError::new("worker_limit", "File extraction limit exceeded.", json!({}))
                }
                _ => ShellError::new(
                    "extract_failed",
                    "The file could not be projected.",
                    json!({}),
                ),
            })
    })
    .await?;
    projections::remember(&key, &report).await;
    Ok(report)
}

pub(super) async fn read_bytes(
    actor: &Binding<'_>,
    row: &WorkspaceFile,
    path: &str,
    maximum: usize,
) -> Result<Vec<u8>, ShellError> {
    if let Some(bytes) = actor.file_drafts.lock().await.bytes(&row.id, maximum) {
        return bytes.ok_or_else(|| storage_error(path, laravel::abort(413)));
    }
    let settings = laravel::resolve::<FileSettings>()
        .await
        .map_err(|e| domain_error(path, e))?;
    files::bounded_contents(actor.scope(), &settings, row, maximum)
        .await
        .map_err(|error| storage_error(path, error))
}

async fn projected(
    actor: &Binding<'_>,
    row: &WorkspaceFile,
    path: &str,
    kind: DocumentKind,
) -> Result<Extraction, ShellError> {
    let settings = laravel::resolve::<Settings>()
        .await
        .map_err(|e| domain_error(path, e))?;
    let ceiling = usize::try_from(settings.process.max_input_bytes).unwrap_or(usize::MAX);
    let bytes = read_bytes(actor, row, path, ceiling).await?;
    project(actor, path, bytes, kind, (*settings).clone()).await
}

/// Worksheets use one-based filenames to remain reachable for all workbook
/// labels. A real Files object always wins over a virtual projection path.
async fn sheet(
    access: &Access<'_, '_>,
    path: &str,
    relative: &str,
) -> Result<(WorkspaceFile, usize), ShellError> {
    let (book, file) = relative.rsplit_once('/').ok_or_else(|| not_found(path))?;
    let index = file
        .strip_suffix(".csv")
        .and_then(|s| s.parse::<usize>().ok())
        .and_then(|index| index.checked_sub(1))
        .ok_or_else(|| not_found(path))?;
    let row = access.resolve(book, path).await?;
    if row.is_folder || !sheets(&row.name) {
        return Err(not_found(path));
    }
    Ok((row, index))
}

#[async_trait]
impl Mount for FilesMount {
    fn description(&self) -> &'static str {
        "Workspace Files, extracted text and rendered documents."
    }

    async fn stat(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
    ) -> Result<Entry, ShellError> {
        let access = Access::for_actor(actor, path).await?;
        if matches!(relative, "" | "by-id") {
            return Ok(entry(path, FileKind::Directory));
        }
        let staged =
            actor
                .file_drafts
                .lock()
                .await
                .virtual_file(path, actor.scope().id(), actor.agent);
        if let Some(row) = staged {
            return if access.allows(row.clone(), path).await? {
                Ok(file_entry(path, &row))
            } else {
                Err(denied(path))
            };
        }
        match access.resolve(relative, path).await {
            Ok(row) => Ok(file_entry(path, &row)),
            Err(error) if error.code == "not_found" => {
                let (book, index) = sheet(&access, path, relative).await?;
                let kind = kind(&book.name).ok_or_else(|| not_found(path))?;
                let report = projected(actor, &book, path, kind).await?;
                let Output::Sheets { sheets } = report.output else {
                    return Err(not_found(path));
                };
                let sheet = sheets.get(index).ok_or_else(|| not_found(path))?;
                let mut item = entry(path, FileKind::File);
                item.metadata.insert("sheet".into(), json!(sheet.name));
                item.version = Some(version(&book));
                Ok(item)
            }
            Err(error) => Err(error),
        }
    }

    async fn list(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
    ) -> Result<Vec<Entry>, ShellError> {
        let access = Access::for_actor(actor, path).await?;
        let mut entries = Vec::new();
        let parent = match relative {
            "" => {
                entries.push(entry(ALIASES, FileKind::Directory));
                None
            }
            "by-id" if !access.root() => {
                return Ok(access
                    .anchors(path)
                    .await?
                    .iter()
                    .take(limit)
                    .map(|row| file_entry(&canonical(&row.id), row))
                    .collect());
            }
            "by-id" => None,
            _ => {
                let row = access.resolve(relative, path).await?;
                if !row.is_folder {
                    if !sheets(&row.name) {
                        return Err(not_readable(path));
                    }
                    let kind = kind(&row.name).ok_or_else(|| not_readable(path))?;
                    let report = projected(actor, &row, path, kind).await?;
                    let Output::Sheets { sheets } = report.output else {
                        return Err(not_readable(path));
                    };
                    return Ok(sheets
                        .iter()
                        .take(limit)
                        .enumerate()
                        .map(|(index, sheet)| {
                            let mut item =
                                entry(&format!("{path}/{}.csv", index + 1), FileKind::File);
                            item.metadata.insert("sheet".into(), json!(sheet.name));
                            item
                        })
                        .collect());
                }
                Some(row.id)
            }
        };
        let mut scan = SCANS;
        let children = access
            .children(parent.as_deref(), path, &mut scan, limit)
            .await?;
        entries.extend(
            children
                .into_iter()
                .filter(|row| !relative.is_empty() || row.name != "by-id")
                .map(|row| {
                    let name = if relative == "by-id" {
                        &row.id
                    } else {
                        &row.name
                    };
                    file_entry(&format!("{path}/{name}"), &row)
                }),
        );
        let staged = actor
            .file_drafts
            .lock()
            .await
            .listing(path, parent.as_deref());
        for (id, item) in staged {
            let row = actor.file_drafts.lock().await.virtual_file(
                &canonical(&id),
                actor.scope().id(),
                actor.agent,
            );
            if let Some(row) = row
                && access.allows(row, path).await?
            {
                entries.retain(|entry| entry.path != item.path);
                entries.push(item);
            }
        }
        entries.truncate(limit);
        Ok(entries)
    }

    async fn read(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        ceiling: usize,
    ) -> Result<Content, ShellError> {
        let access = Access::for_actor(actor, path).await?;
        let staged =
            actor
                .file_drafts
                .lock()
                .await
                .virtual_file(path, actor.scope().id(), actor.agent);
        let row = match staged {
            Some(row) if access.allows(row.clone(), path).await? => row,
            Some(_) => return Err(denied(path)),
            None => match access.resolve(relative, path).await {
                Ok(row) => row,
                Err(error) if error.code == "not_found" => {
                    let (book, index) = sheet(&access, path, relative).await?;
                    let kind = kind(&book.name).ok_or_else(|| not_found(path))?;
                    let report = projected(actor, &book, path, kind).await?;
                    let Output::Sheets { sheets } = report.output else {
                        return Err(not_found(path));
                    };
                    let sheet = sheets
                        .into_iter()
                        .nth(index)
                        .ok_or_else(|| not_found(path))?;
                    return content(path, sheet.csv.into_bytes(), Some(version(&book)), ceiling);
                }
                Err(error) => return Err(error),
            },
        };
        if row.is_folder {
            return Err(not_readable(path));
        }
        let bytes = if let Some(kind) = kind(&row.name).filter(|kind| *kind != DocumentKind::Csv) {
            let report = projected(actor, &row, path, kind).await?;
            match report.output {
                Output::Image { format, width, height, color } => {
                    json!({"format": format, "width": width, "height": height, "color": color, "needs_ocr": true}).to_string().into_bytes()
                }
                _ => {
                    let mut text = report.searchable_text();
                    if report.needs_ocr() {
                        text.push_str("\n[needs_ocr: no text layer]\n");
                    }
                    text.into_bytes()
                }
            }
        } else {
            read_bytes(actor, &row, path, ceiling).await?
        };
        content(path, bytes, Some(version(&row)), ceiling)
    }

    async fn write(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        write: &Write,
    ) -> Result<Changed, ShellError> {
        if actor.record_drafts.is_none() {
            return Err(not_writable(path));
        }
        let access = Access::for_actor(actor, path).await?;
        match write {
            Write::Rendered { bytes, mime, base } => {
                drafts::stage(&access, path, relative, bytes, mime, base.as_deref()).await
            }
            Write::Content {
                text,
                version,
                mode,
            } if actor.context.staged_vfs.is_some() => {
                stage_text(
                    &access,
                    path,
                    relative,
                    text,
                    version.as_deref(),
                    Some(mode),
                )
                .await
            }
            Write::Overwrite { bytes, version } if actor.context.staged_vfs.is_some() => {
                let text = std::str::from_utf8(bytes)
                    .map_err(|_| ShellError::invalid("A Files text write requires UTF-8."))?;
                stage_text(&access, path, relative, text, version.as_deref(), None).await
            }
            _ => Err(not_writable(path)),
        }
    }
}

/// Adapt text callbacks and shell redirects to the same byte journal as
/// renders. Capture the visible version even when the caller supplied none.
async fn stage_text(
    access: &Access<'_, '_>,
    path: &str,
    relative: &str,
    text: &str,
    expected: Option<&str>,
    mode: Option<&WriteMode>,
) -> Result<Changed, ShellError> {
    let actor = access.actor;
    let staged = actor
        .file_drafts
        .lock()
        .await
        .virtual_file(path, actor.scope().id(), actor.agent);
    let current = if let Some(row) = staged {
        if !access.allows(row.clone(), path).await? {
            return Err(denied(path));
        }
        Some(row)
    } else {
        match access.resolve(relative, path).await {
            Ok(row) if row.is_folder => return Err(not_writable(path)),
            Ok(row) => Some(row),
            Err(error) if error.code == "not_found" => None,
            Err(error) => return Err(error),
        }
    };
    let base = current.as_ref().map(version);
    if expected.is_some() && expected != base.as_deref()
        || matches!(mode, Some(WriteMode::Create)) && current.is_some()
    {
        return Err(domain_error(path, laravel::abort(409)));
    }
    if matches!(mode, Some(WriteMode::Overwrite)) && current.is_none() {
        return Err(not_found(path));
    }
    let mime = current
        .as_ref()
        .and_then(|row| row.mime_type.as_deref())
        .unwrap_or("text/plain");
    if !mime.starts_with("text/")
        && !matches!(
            mime,
            "application/json" | "application/x-ndjson" | "application/xml"
        )
    {
        return Err(not_writable(path));
    }
    let mut bytes = if let Some(row) = &current
        && matches!(mode, Some(WriteMode::Append))
    {
        let settings = laravel::resolve::<FileSettings>()
            .await
            .map_err(|error| domain_error(path, error))?;
        let limit = settings.max_upload_bytes.saturating_sub(text.len());
        let bytes = read_bytes(actor, row, path, limit).await?;
        std::str::from_utf8(&bytes).map_err(|_| not_writable(path))?;
        bytes
    } else {
        Vec::new()
    };
    bytes.extend_from_slice(text.as_bytes());
    drafts::stage(access, path, relative, &bytes, mime, base.as_deref()).await
}
