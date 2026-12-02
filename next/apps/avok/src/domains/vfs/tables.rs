//! Table names, schema and row exports. All records enter through the Tables
//! and Lists domain with the same authorized workspace capability.

use async_trait::async_trait;
use laravel::str::Uuid;
use serde_json::{Value, json};
use vfs_shell::{Content, Entry, FileKind, PageLimits, ShellError};

use crate::{
    domains::{
        tables_lists::{rows, views},
        workspace_view::WorkspaceView,
    },
    models::tables::{DataTable, DataTableColumn},
};

use super::{
    Binding,
    mounts::{
        Changed, Mount, ReadChunk, Write, WriteMode, content, domain_error, entry, not_found,
        not_readable, not_writable, slug, suffix,
    },
};

/// Read projections of active tables and their explicitly addressed trash.
pub(super) struct TablesMount;

#[async_trait]
impl Mount for TablesMount {
    fn description(&self) -> &'static str {
        "Data tables and schema, rows and views."
    }

    async fn stat(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
    ) -> Result<Entry, ShellError> {
        let view = workspace(actor, path).await?;
        if matches!(relative, "" | "by-id") {
            let mut item = entry(path, FileKind::Directory);
            item.alias = relative == "by-id";
            return Ok(item);
        }
        let (table, rest) = resolve(&view, path, relative).await?;
        let kind = match rest {
            "" | "rows" | "rows/by-id" | "rows/.trash" | "views" => FileKind::Directory,
            "schema.json" | "rows.ndjson" | "rows.csv" => FileKind::File,
            _ => {
                self.read(actor, path, relative, 20 * 1024 * 1024).await?;
                FileKind::File
            }
        };
        let mut item = table_entry(path, &table, rest, kind);
        if matches!(rest, "rows.ndjson" | "rows.csv") {
            item.metadata.insert("paged_collection".into(), json!(true));
        }
        Ok(item)
    }

    async fn list(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
    ) -> Result<Vec<Entry>, ShellError> {
        let view = workspace(actor, path).await?;
        if matches!(relative, "" | "by-id") {
            let tables = views::tables(&view, count(limit))
                .await
                .map_err(|error| domain_error(path, error))?;
            let mut by_id = entry("/tables/by-id", FileKind::Directory);
            by_id.alias = true;
            return Ok((relative.is_empty())
                .then_some(by_id)
                .into_iter()
                .chain(tables.iter().map(|table| {
                    let name = if relative == "by-id" {
                        table.id.to_string()
                    } else {
                        token(table, &tables)
                    };
                    table_entry(&format!("{path}/{name}"), table, "", FileKind::Directory)
                }))
                .take(limit)
                .collect());
        }
        let (table, rest) = resolve(&view, path, relative).await?;
        match rest {
            "" => Ok([
                ("schema.json", FileKind::File),
                ("rows.ndjson", FileKind::File),
                ("rows.csv", FileKind::File),
                ("rows", FileKind::Directory),
                ("views", FileKind::Directory),
            ]
            .into_iter()
            .take(limit)
            .map(|(name, kind)| table_entry(&format!("{path}/{name}"), &table, name, kind))
            .collect()),
            "rows" => Ok(vec![table_entry(
                &format!("{path}/by-id"),
                &table,
                "rows/by-id",
                FileKind::Directory,
            )]),
            "rows/by-id" | "rows/.trash" => {
                let rows =
                    views::row_page(&view, &table, rest == "rows/.trash", count(limit), None)
                        .await
                        .map_err(|error| domain_error(path, error))?;
                Ok(rows
                    .data
                    .iter()
                    .map(|row| {
                        table_entry(
                            &format!("{path}/{}.json", row.id),
                            &table,
                            &format!("{rest}/{}.json", row.id),
                            FileKind::File,
                        )
                    })
                    .collect())
            }
            "views" => Ok(views::saved_views(&view, &table)
                .await
                .map_err(|error| domain_error(path, error))?
                .into_iter()
                .filter_map(|row| {
                    let name = format!("{}.json", row["id"].as_str()?);
                    Some(table_entry(
                        &format!("{path}/{name}"),
                        &table,
                        &format!("views/{name}"),
                        FileKind::File,
                    ))
                })
                .take(limit)
                .collect()),
            _ => Err(not_readable(path)),
        }
    }

    async fn read(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        ceiling: usize,
    ) -> Result<Content, ShellError> {
        let view = workspace(actor, path).await?;
        if matches!(relative, "" | "by-id") {
            return Err(not_readable(path));
        }
        let (table, rest) = resolve(&view, path, relative).await?;
        if matches!(rest, "rows.ndjson" | "rows.csv") {
            let chunk = export(
                &view,
                &table,
                path,
                rest,
                PageLimits {
                    entries: 2000,
                    bytes: ceiling,
                    scanned: 2000,
                    content: ceiling,
                },
                None,
            )
            .await?;
            if chunk.next.is_some() {
                return Err(ShellError::invalid(
                    "Table export exceeds the full-read budget. Read it in pages.",
                ));
            }
            return content(path, chunk.bytes, None, ceiling);
        }
        let value = match rest {
            "schema.json" => views::schema(&view, &table)
                .await
                .map_err(|error| domain_error(path, error))?,
            "" | "rows" | "rows/by-id" | "rows/.trash" | "views" => return Err(not_readable(path)),
            _ if rest.starts_with("views/") => {
                let id = rest
                    .strip_prefix("views/")
                    .and_then(|name| name.strip_suffix(".json"))
                    .ok_or_else(|| not_found(path))?;
                views::saved_views(&view, &table)
                    .await
                    .map_err(|error| domain_error(path, error))?
                    .into_iter()
                    .find(|row| row["id"] == id)
                    .ok_or_else(|| not_found(path))?
            }
            _ => {
                let (id, trashed) = row_id(rest).ok_or_else(|| not_found(path))?;
                let row = views::row(&view, &table, id, trashed)
                    .await
                    .map_err(|error| domain_error(path, error))?;
                let columns = views::columns(&view, &table)
                    .await
                    .map_err(|error| domain_error(path, error))?;
                views::row_payload(&view, &table, &row, &columns)
                    .await
                    .map_err(|error| domain_error(path, error))?
            }
        };
        let version = value["version"].as_str().map(str::to_owned);
        let bytes = serde_json::to_vec_pretty(&value)
            .map_err(|_| ShellError::invalid("Table metadata could not be encoded."))?;
        content(path, bytes, version, ceiling)
    }

    async fn page(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limits: PageLimits,
        state: Option<Value>,
    ) -> Result<Option<ReadChunk>, ShellError> {
        if !matches!(
            relative.rsplit('/').next(),
            Some("rows.ndjson" | "rows.csv")
        ) {
            return Ok(None);
        }
        let view = workspace(actor, path).await?;
        let (table, rest) = resolve(&view, path, relative).await?;
        if !matches!(rest, "rows.ndjson" | "rows.csv") {
            return Ok(None);
        }
        export(&view, &table, path, rest, limits, state)
            .await
            .map(Some)
    }
    async fn write(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        write: &Write,
    ) -> Result<Changed, ShellError> {
        let view = workspace(actor, path).await?;
        let (table, rest) = resolve(&view, path, relative).await?;
        let columns = views::columns(&view, &table)
            .await
            .map_err(|error| domain_error(path, error))?;
        let facts = actor.editor_facts(path).await?;
        let editor = actor.editor(&facts);
        if rest == "rows/new.json" {
            let bytes = match write {
                Write::Content {
                    text,
                    mode: WriteMode::Create,
                    version: None,
                } => text.as_bytes(),
                Write::Overwrite {
                    bytes,
                    version: None,
                } => bytes,
                _ => return Err(not_writable(path)),
            };
            actor.require_domain_tool("add_table_row", path).await?;
            let payload: RowPatch = serde_json::from_slice(bytes).map_err(|_| invalid_row())?;
            if !payload.base.is_empty() {
                return Err(invalid_row());
            }
            let cells = resolve_cells(&columns, payload.data)?;
            let row = rows::create_row(&editor, table.id, cells)
                .await
                .map_err(|error| domain_error(path, error))?;
            return changed_row(&view, &table, row.id, path, "created").await;
        }
        let (id, trashed) = row_id(rest).ok_or_else(|| not_writable(path))?;
        match (write, trashed) {
            (Write::Patch { source, version }, false) => {
                actor.require_domain_tool("update_table_row", path).await?;
                let patch: RowPatch = serde_json::from_str(source).map_err(|_| invalid_row())?;
                if patch.data.is_empty() {
                    return Err(invalid_row());
                }
                let base = resolve_cells(&columns, patch.base)?;
                let changes = resolve_cells(&columns, patch.data)?;
                // Check reads against the same table lock as ordinary row writes.
                views::lock_table(&view, table.id)
                    .await
                    .map_err(|error| domain_error(path, error))?;
                let row = views::row(&view, &table, id, false)
                    .await
                    .map_err(|error| domain_error(path, error))?;
                if base
                    .iter()
                    .any(|(key, value)| row.data.get(key).unwrap_or(&Value::Null) != value)
                {
                    return Err(ShellError::new(
                        "conflict",
                        "Some of the row's base cells changed.",
                        json!({"path": path}),
                    ));
                }
                rows::update_row(
                    &editor,
                    table.id,
                    id,
                    changes,
                    rows::CellEdit::Merge,
                    version.as_deref(),
                )
                .await
                .map_err(|error| domain_error(path, error))?;
                changed_row(&view, &table, id, path, "updated").await
            }
            (Write::Remove { .. }, false) => {
                actor.require_domain_tool("delete_table_row", path).await?;
                rows::trash_row(&editor, table.id, id, None)
                    .await
                    .map_err(|error| domain_error(path, error))?;
                changed_row(&view, &table, id, path, "trashed").await
            }
            (Write::Move { destination, .. }, true) => {
                actor.require_domain_tool("delete_table_row", path).await?;
                let target = destination
                    .strip_prefix("/tables/")
                    .ok_or_else(|| not_writable(destination))?;
                let (destination_table, rest) = resolve(&view, destination, target).await?;
                if destination_table.id != table.id
                    || !(matches!(rest, "rows" | "rows/by-id") || row_id(rest) == Some((id, false)))
                {
                    return Err(not_writable(destination));
                }
                rows::restore_row(&editor, table.id, id, None)
                    .await
                    .map_err(|error| domain_error(path, error))?;
                changed_row(&view, &table, id, destination, "restored").await
            }
            _ => Err(not_writable(path)),
        }
    }
}

/// Keep each record complete. A continuation starts after the last admitted
/// row using the exact same typed keyset as the domain's row listing.
async fn export(
    view: &WorkspaceView,
    table: &DataTable,
    path: &str,
    rest: &str,
    limits: PageLimits,
    state: Option<Value>,
) -> Result<ReadChunk, ShellError> {
    let csv = rest == "rows.csv";
    let mut cursor = state
        .as_ref()
        .and_then(|state| state["cursor"].as_str())
        .map(str::to_owned);
    let columns = views::columns(view, table)
        .await
        .map_err(|error| domain_error(path, error))?;
    let mut bytes = if csv && cursor.is_none() {
        csv_record(columns.iter().map(|column| column.name.as_str()))?
    } else {
        Vec::new()
    };
    let mut returned = 0;
    for _ in 0..limits.entries.min(limits.scanned) {
        let page = views::row_page(view, table, false, 1, cursor.as_deref())
            .await
            .map_err(|error| domain_error(path, error))?;
        let Some(row) = page.data.first() else {
            cursor = None;
            break;
        };
        let data = views::row_payload(view, table, row, &columns)
            .await
            .map_err(|error| domain_error(path, error))?;
        let record = if csv {
            let cells: Vec<_> = columns
                .iter()
                .map(|column| {
                    let cell = row.data.get(column.id.to_string()).unwrap_or(&Value::Null);
                    match cell {
                        Value::Null => String::new(),
                        Value::String(value) => value.clone(),
                        other => other.to_string(),
                    }
                })
                .collect();
            csv_record(cells.iter().map(String::as_str))?
        } else {
            format!(
                "{}\n",
                json!({
                    "id": data["id"], "path": data["path"], "version": data["version"],
                    "data": data["data"], "data_by_column_id": data["data_by_column_id"],
                })
            )
            .into_bytes()
        };
        if bytes.len().saturating_add(record.len()) > limits.bytes {
            if returned == 0 {
                return Err(ShellError::invalid(
                    "A table row exceeds the byte budget. Raise maxBytes to continue.",
                ));
            }
            break;
        }
        bytes.extend(record);
        returned += 1;
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    Ok(ReadChunk {
        poll: None,
        bytes,
        returned,
        next: cursor.map(|cursor| json!({"cursor": cursor})),
    })
}

fn csv_record<'a>(cells: impl IntoIterator<Item = &'a str>) -> Result<Vec<u8>, ShellError> {
    let mut writer = csv::WriterBuilder::new().from_writer(Vec::new());
    writer
        .write_record(cells)
        .map_err(|_| ShellError::invalid("Table row could not be encoded as CSV."))?;
    writer
        .into_inner()
        .map_err(|_| ShellError::invalid("Table row could not be encoded as CSV."))
}

async fn resolve<'a>(
    view: &WorkspaceView,
    path: &str,
    relative: &'a str,
) -> Result<(DataTable, &'a str), ShellError> {
    let (name, rest) = relative.split_once('/').unwrap_or((relative, ""));
    if name == "by-id" {
        let (id, rest) = rest.split_once('/').unwrap_or((rest, ""));
        let id = Uuid::parse_str(id).map_err(|_| not_found(path))?;
        let table = views::live_table(view, id)
            .await
            .map_err(|error| domain_error(path, error))?;
        return Ok((table, rest));
    }
    let mut matches: Vec<_> = views::tables(view, 10001)
        .await
        .map_err(|error| domain_error(path, error))?
        .into_iter()
        .filter(|table| {
            let label = slug(&table.name);
            label == name || suffix(&label, &table.id.to_string()) == name
        })
        .collect();
    if matches.len() == 1 {
        return matches
            .pop()
            .map(|table| (table, rest))
            .ok_or_else(|| not_found(path));
    }
    if matches.is_empty() {
        return Err(not_found(path));
    }
    Err(ShellError::new(
        "ambiguous_match",
        "Table name is ambiguous.",
        json!({"path": path}),
    ))
}

fn token(table: &DataTable, tables: &[DataTable]) -> String {
    let label = slug(&table.name);
    if tables
        .iter()
        .filter(|other| slug(&other.name) == label)
        .take(2)
        .count()
        > 1
    {
        suffix(&label, &table.id.to_string())
    } else {
        label
    }
}

fn table_entry(path: &str, table: &DataTable, rest: &str, kind: FileKind) -> Entry {
    let mut item = entry(path, kind);
    let base = format!("/tables/by-id/{}", table.id);
    item.canonical_path = Some(if rest.is_empty() {
        base
    } else {
        format!("{base}/{rest}")
    });
    item.metadata
        .insert("backend_type".into(), json!("data_table"));
    item.metadata.insert("backend_id".into(), json!(table.id));
    item
}

fn row_id(rest: &str) -> Option<(Uuid, bool)> {
    let tail = rest.strip_prefix("rows/")?;
    let (tail, trash) = tail
        .strip_prefix(".trash/")
        .map_or((tail, false), |suffix| (suffix, true));
    let tail = tail.strip_prefix("by-id/").unwrap_or(tail);
    let id = tail.strip_suffix(".json").unwrap_or(tail).parse().ok()?;
    Some((id, trash))
}

pub(super) fn count(limit: usize) -> u32 {
    u32::try_from(limit).unwrap_or(10_001).clamp(1, 10_001)
}

pub(super) async fn workspace(
    actor: &Binding<'_>,
    path: &str,
) -> Result<WorkspaceView, ShellError> {
    WorkspaceView::for_agent(actor.scope(), actor.agent, actor.represented())
        .await
        .map_err(|error| domain_error(path, error))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RowPatch {
    data: rows::Cells,
    #[serde(default)]
    base: rows::Cells,
}

fn invalid_row() -> ShellError {
    ShellError::invalid("Expected a row object with data and optional base column maps.")
}

fn resolve_cells(columns: &[DataTableColumn], raw: rows::Cells) -> Result<rows::Cells, ShellError> {
    let ids: std::collections::BTreeMap<_, _> = columns
        .iter()
        .map(|column| (column.id.to_string(), column))
        .collect();
    let mut resolved = rows::Cells::new();
    for (name, value) in raw {
        let column = match ids.get(&name) {
            Some(column) => *column,
            None => {
                let mut matching = columns.iter().filter(|column| column.name == name);
                let Some(column) = matching.next() else {
                    return Err(ShellError::invalid("Unknown table column."));
                };
                if matching.next().is_some() {
                    return Err(ShellError::new(
                        "ambiguous_match",
                        "Use a column ID for duplicate names.",
                        json!({"column": name}),
                    ));
                }
                column
            }
        };
        if resolved.insert(column.id.to_string(), value).is_some() {
            return Err(ShellError::invalid(
                "A table column was supplied more than once.",
            ));
        }
    }
    Ok(resolved)
}

async fn changed_row(
    view: &WorkspaceView,
    table: &DataTable,
    id: Uuid,
    path: &str,
    status: &'static str,
) -> Result<Changed, ShellError> {
    let rest = if status == "trashed" {
        format!("rows/.trash/{id}.json")
    } else {
        format!("rows/by-id/{id}.json")
    };
    let mut entry = table_entry(path, table, &rest, FileKind::File);
    entry
        .metadata
        .insert("backend_type".into(), json!("data_table_row"));
    entry.metadata.insert("backend_id".into(), json!(id));
    entry.version = rows::version_token(view.scope(), table.id, id, status == "trashed")
        .await
        .map_err(|error| domain_error(path, error))?;
    Ok(Changed {
        entry,
        status,
        detail: json!({"id": id}),
    })
}
