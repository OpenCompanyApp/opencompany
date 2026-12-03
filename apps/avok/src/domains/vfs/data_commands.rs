//! Shell adapters for SQL and document rendering. The async host supplies
//! authorized sources. The shell routes every mutation through its overlay.

use std::{collections::BTreeSet, time::Instant};

use serde_json::{Map, Value, json};
use vfs_shell::{CommandContext, CommandHelp, CommandOutput, ShellError, SqlArgs, SqlOutputFormat};

use crate::{
    config::vfs::Settings,
    domains::tables_lists::views,
    models::tables::{DataTable, DataTableColumn, DataTableRow},
};

use super::{
    Binding,
    audit::Audit,
    file_worker::{
        self, Answer, Column, ColumnKind, InputKind, OutputFormat, Query, Relation, Rows,
    },
    files,
    host::{self, Request},
    mounts::{domain_error, not_writable},
    tables,
};

pub(super) const NAMES: &[&str] = &["sql", "render"];
const INTO_BYTES: usize = 2 * 1024 * 1024;
const CATALOG_SCAN: usize = 10_000;

/// Commands share the existing blocking-to-async bridge. They cannot act
/// as separate tools or dynamically select a workspace or principal.
pub(super) struct Commands<'a> {
    pub requests: &'a tokio::sync::mpsc::Sender<Request>,
    pub name: &'static str,
}

pub(super) fn help(name: &str) -> CommandHelp {
    let (summary, usage, markdown) = if name == "sql" {
        (
            "Query permitted Tables and tabular Files.",
            "sql --sources | sql [--format table|csv|json] [--into TABLE] 'SELECT …'",
            "Run sql --sources for relation names. --into appends complete results to an existing Table. Alias result columns to match the destination.",
        )
    } else {
        (
            "Render documents and charts into Files.",
            "render pdf|pdf-json|xlsx|docx|chart [SOURCE|-] > /files/NAME",
            "Use a VFS source file or stdin. pdf takes Typst, and the other formats take a JSON object with the renderer's input fields. Choose the output extension that matches the job.",
        )
    };
    CommandHelp {
        summary: summary.into(),
        usage: usage.into(),
        markdown: markdown.into(),
    }
}

impl vfs_shell::Command for Commands<'_> {
    fn supports_dry_run(&self) -> bool {
        true
    }

    fn run(&self, cx: &mut CommandContext<'_, '_>) -> Result<CommandOutput, ShellError> {
        cx.checkpoint()?;
        if self.name == "sql" {
            self.sql(cx)
        } else {
            self.render(cx)
        }
    }
}

impl Commands<'_> {
    fn sql(&self, cx: &mut CommandContext<'_, '_>) -> Result<CommandOutput, ShellError> {
        let display = cx.stdout_budget();
        if cx.argv() == ["--sources"] {
            return host::call(self.requests, |reply| Request::SqlSources(display, reply));
        }
        let args = SqlArgs::parse(cx.argv())?;
        let statement = args.query.to_owned();
        let format = match args.format {
            SqlOutputFormat::Display => OutputFormat::Table,
            SqlOutputFormat::Csv => OutputFormat::Csv,
            SqlOutputFormat::Json => OutputFormat::Json,
        };
        let into = args.into.map(str::to_owned);
        let target = if let Some(into) = into {
            let path = if into.starts_with('/') {
                into
            } else if into.parse::<laravel::str::Uuid>().is_ok() {
                format!("/tables/by-id/{into}")
            } else {
                format!("/tables/{into}")
            };
            let path = vfs_shell::normalize_path(&path, "/");
            if !path.starts_with("/tables/") {
                return Err(not_writable(&path));
            }
            cx.authorize_write(&path)?;
            Some(path)
        } else {
            None
        };
        let answer = host::call(self.requests, |reply| {
            Request::Sql(statement, format, display, target.clone(), reply)
        })?;
        if let Some((table, rows)) = answer.1 {
            let path = format!("{table}/rows/new.json");
            for data in rows {
                cx.checkpoint()?;
                let row = serde_json::to_vec(&json!({"data": data}))
                    .map_err(|_| ShellError::invalid("Could not encode SQL result row."))?;
                cx.filesystem().overwrite(&path, &row, None)?;
            }
        }
        Ok(vfs_shell::sql_segment(answer.0.text, answer.0.truncated))
    }

    fn render(&self, cx: &mut CommandContext<'_, '_>) -> Result<CommandOutput, ShellError> {
        let argv = cx.argv().to_vec();
        let usage = || ShellError::invalid(help("render").usage);
        let (format, source, target, redirected) = match argv.as_slice() {
            [format] => (format, "-", cx.take_stdout_file().ok_or_else(usage)?, true),
            [format, source] => (
                format,
                source.as_str(),
                cx.take_stdout_file().ok_or_else(usage)?,
                true,
            ),
            [format, flag, target] if flag == "--out" => (format, "-", target.clone(), false),
            [format, source, flag, target] if flag == "--out" => {
                (format, source.as_str(), target.clone(), false)
            }
            _ => return Err(usage()),
        };
        if !matches!(
            format.as_str(),
            "pdf" | "pdf-json" | "xlsx" | "docx" | "chart"
        ) {
            return Err(usage());
        }
        let cwd = cx.session().cwd.clone();
        let target = vfs_shell::normalize_path(&target, &cwd);
        if !target.starts_with("/files/") {
            return Err(not_writable(&target));
        }
        cx.authorize_write(&target)?;
        let base = match cx.filesystem().stat(&target) {
            Ok(entry) if entry.kind == vfs_shell::FileKind::File => entry.version,
            Ok(_) => return Err(not_writable(&target)),
            Err(error) if error.code == "not_found" => None,
            Err(error) => return Err(error),
        };
        let bytes = if source == "-" {
            cx.stdin().to_vec()
        } else {
            let ceiling = cx.limits().content_bytes;
            let source = vfs_shell::normalize_path(source, &cwd);
            cx.filesystem().read_content(&source, ceiling)?.bytes
        };
        let output = host::call(self.requests, |reply| {
            Request::Render(format.clone(), bytes, reply)
        })?;
        let expected = format!(".{}", output.extension);
        if !target.to_ascii_lowercase().ends_with(&expected) {
            return Err(ShellError::invalid(format!(
                "Render output requires the {expected} extension."
            )));
        }
        // Render output enters the same staging, preview and audit requests as
        // other writes, carrying an explicit type and binary-safe contents.
        let result = cx.filesystem().write_rendered(
            &target,
            output.bytes.into_vec(),
            output.media_type,
            base,
        )?;
        Ok(CommandOutput {
            stdout: if redirected {
                Vec::new()
            } else {
                format!("{} {}\n", result.status, result.path).into_bytes()
            },
            ..Default::default()
        })
    }
}

/// Resolved result for a shell write, with immutable Table identity and
/// destination column UUIDs instead of the caller's possibly ambiguous name.
pub(super) type SqlReply = (Answer, Option<(String, Vec<Map<String, Value>>)>);

/// Authorize catalog objects and capture bounded data before dispatching to the
/// worker. The deadline covers the source reads as well as the child process.
pub(super) async fn execute_sql(
    actor: &Binding<'_>,
    statement: String,
    format: OutputFormat,
    display: usize,
    into: Option<&str>,
    audit: &mut Audit,
    shell_deadline: tokio::time::Instant,
) -> Result<SqlReply, ShellError> {
    let settings = laravel::resolve::<Settings>()
        .await
        .map_err(|error| domain_error("/tables", error))?;
    let deadline = shell_deadline.min(tokio::time::Instant::now() + settings.sql.timeout);
    tokio::time::timeout_at(deadline, async {
        let names =
            opencompany_sql::referenced_tables(&statement).map_err(|error| match error {
                opencompany_sql::Error::QuerySize => {
                    limit("SQL statement exceeds the parser limit.")
                }
                _ => {
                    ShellError::invalid("Expected one read-only SQL query over permitted sources.")
                }
            })?;
        let view = tables::workspace(actor, "/tables").await?;
        let destination = if let Some(path) = into {
            actor.require_domain_tool("add_table_row", path).await?;
            let relative = path
                .strip_prefix("/tables/")
                .ok_or_else(|| not_writable(path))?;
            let (table, rest) = tables::resolve(&view, path, relative).await?;
            if !rest.is_empty() {
                return Err(not_writable(path));
            }
            let facts = actor.editor_facts(path).await?;
            actor
                .mount_editor(&facts)
                .authorize(
                    table.id.to_string(),
                    opencompany_authz::policy::ActionClass::ReversibleEdit,
                )
                .map_err(|error| domain_error(path, error))?;
            let columns = views::columns(&view, &table)
                .await
                .map_err(|e| domain_error(path, e))?;
            Some((table_path(&table), columns))
        } else {
            None
        };
        let mut sources = Packed::new(
            settings
                .sql
                .max_input_bytes
                .min(settings.process.max_input_bytes as usize),
        );
        if !names.is_empty() {
            for table in table_catalog(&view).await? {
                let path = table_path(&table);
                let name = opencompany_sql::table_name_for_path(&path);
                if names.contains(&name) {
                    sources.check_count(settings.sources)?;
                    let start = Instant::now();
                    let result =
                        append_table(actor, &view, &table, &path, name, &mut sources).await;
                    audit_read(audit, actor, &path, start, &result)?;
                    result?;
                }
            }
            for (file, kind) in files::tabular(actor, CATALOG_SCAN + 1).await? {
                let path = files::canonical(&file.id);
                let name = opencompany_sql::table_name_for_path(&path);
                if names.contains(&name) {
                    sources.check_count(settings.sources)?;
                    let start = Instant::now();
                    let result = files::read_bytes(actor, &file, &path, sources.remaining())
                        .await
                        .map_err(|error| {
                            if error.code == "file_too_large" {
                                limit("SQL input byte limit exceeded.")
                            } else {
                                error
                            }
                        });
                    audit_read(audit, actor, &path, start, &result)?;
                    sources.push(name, kind, &result?)?;
                }
            }
        }
        let request = Query {
            statement,
            format,
            relations: sources.relations,
            display_bytes: display,
            into_bytes: into.map(|_| INTO_BYTES),
            input_bytes: sources.maximum,
            memory_bytes: settings.sql.memory_bytes,
            timeout_ms: deadline
                .saturating_duration_since(tokio::time::Instant::now())
                .as_millis() as u64,
            rows: settings.sql.max_rows,
        };
        let mut answer = file_worker::run_sql((*settings).clone(), request, sources.bytes).await?;
        let staged = if let (Some((path, columns)), Some(rows)) = (destination, answer.into.take())
        {
            let rows = destination_rows(&path, &columns, rows)?;
            Some((path, rows))
        } else {
            None
        };
        Ok((answer, staged))
    })
    .await
    .map_err(|_| limit("SQL query timed out."))?
}

fn audit_read<T>(
    audit: &mut Audit,
    actor: &Binding<'_>,
    path: &str,
    start: Instant,
    result: &Result<T, ShellError>,
) -> Result<(), ShellError> {
    audit
        .record(
            actor,
            "sql_source",
            path,
            start,
            result.as_ref().map(|_| None),
        )
        .map_err(|error| domain_error(path, error))
}

/// SQL relation names are computed from the same canonical paths as the
/// catalog, so they remain stable when discovery order or row data changes.
pub(super) async fn sql_sources(
    actor: &Binding<'_>,
    display: usize,
) -> Result<CommandOutput, ShellError> {
    let view = tables::workspace(actor, "/tables").await?;
    let mut manifest = table_catalog(&view)
        .await?
        .iter()
        .map(|table| (table_path(table), table.name.clone()))
        .collect::<Vec<_>>();
    manifest.extend(
        files::tabular(actor, CATALOG_SCAN + 1)
            .await?
            .into_iter()
            .map(|(row, _)| (files::canonical(&row.id), row.name)),
    );
    manifest.sort_unstable();
    let mut stdout = String::new();
    let mut truncated = false;
    for (path, label) in manifest {
        let name = opencompany_sql::table_name_for_path(&path);
        let line = format!("{name}\t{path}\t{}\n", json!(label));
        if line.len() > display.saturating_sub(stdout.len()) {
            truncated = true;
            break;
        }
        stdout.push_str(&line);
    }
    Ok(vfs_shell::sql_segment(stdout, truncated))
}

async fn table_catalog(
    view: &crate::domains::workspace_view::WorkspaceView,
) -> Result<Vec<DataTable>, ShellError> {
    let tables = views::tables(view, (CATALOG_SCAN + 1) as u32)
        .await
        .map_err(|e| domain_error("/tables", e))?;
    if tables.len() > CATALOG_SCAN {
        return Err(limit("SQL Table catalog scan exceeded."));
    }
    Ok(tables)
}

pub(super) fn table_path(table: &DataTable) -> String {
    format!("/tables/by-id/{}", table.id)
}

struct Packed {
    maximum: usize,
    bytes: Vec<u8>,
    relations: Vec<Relation>,
}

impl Packed {
    fn new(maximum: usize) -> Self {
        Self {
            maximum,
            bytes: Vec::new(),
            relations: Vec::new(),
        }
    }

    fn check_count(&self, maximum: usize) -> Result<(), ShellError> {
        if self.relations.len() >= maximum {
            return Err(limit("SQL source count exceeded."));
        }
        Ok(())
    }

    fn remaining(&self) -> usize {
        self.maximum.saturating_sub(self.bytes.len())
    }

    fn append(&mut self, bytes: &[u8]) -> Result<(), ShellError> {
        if bytes.len() > self.remaining() {
            return Err(limit("SQL input byte limit exceeded."));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn push(&mut self, name: String, kind: InputKind, bytes: &[u8]) -> Result<(), ShellError> {
        self.append(bytes)?;
        self.relations.push(Relation {
            name,
            kind,
            length: bytes.len(),
        });
        Ok(())
    }
}

/// Serialize typed row values from bounded pages. Use staged rows when the
/// same shell already changed this Table. UUIDs disambiguate duplicate labels.
async fn append_table(
    actor: &Binding<'_>,
    view: &crate::domains::workspace_view::WorkspaceView,
    table: &DataTable,
    path: &str,
    name: String,
    packed: &mut Packed,
) -> Result<(), ShellError> {
    let columns = views::columns(view, table)
        .await
        .map_err(|e| domain_error(path, e))?;
    let col = columns
        .iter()
        .map(|column| {
            let name = if columns
                .iter()
                .filter(|other| other.name == column.name)
                .take(2)
                .count()
                > 1
            {
                column.id.to_string()
            } else {
                column.name.clone()
            };
            let kind = match column.r#type.as_str() {
                "checkbox" | "boolean" => ColumnKind::Boolean,
                "number" | "currency" | "percent" | "rating" => ColumnKind::Number,
                _ => ColumnKind::Text,
            };
            (column.id.to_string(), Column { name, kind })
        })
        .collect::<Vec<_>>();
    if col.is_empty() {
        return Err(ShellError::invalid(
            "SQL needs a Table with at least one column.",
        ));
    }
    let begin = packed.bytes.len();
    let mut append = |row: DataTableRow| -> Result<(), ShellError> {
        let data = col
            .iter()
            .map(|(id, column)| {
                let value = row.data.get(id).cloned().unwrap_or(Value::Null);
                let normalized = match (&column.kind, value) {
                    (ColumnKind::Text, value) if !value.is_null() && !value.is_string() => {
                        json!(value.to_string())
                    }
                    (ColumnKind::Number, Value::String(value)) => value
                        .parse::<f64>()
                        .ok()
                        .filter(|value| value.is_finite())
                        .map_or(Value::Null, |v| json!(v)),
                    (ColumnKind::Boolean, Value::String(value)) => {
                        value.parse::<bool>().ok().map_or(Value::Null, |v| json!(v))
                    }
                    (_, value) => value,
                };
                (column.name.clone(), normalized)
            })
            .collect::<Map<_, _>>();
        let mut line = serde_json::to_vec(&data)
            .map_err(|_| ShellError::invalid("Could not encode a Table row."))?;
        line.push(b'\n');
        packed.append(&line)
    };
    if let Some(rows) = tables::staged_rows(actor, view, table, path, false, None).await? {
        for row in rows {
            append(row)?;
        }
    } else {
        let mut cursor = None;
        loop {
            let page = views::row_page(view, table, false, 128, cursor.as_deref())
                .await
                .map_err(|e| domain_error(path, e))?;
            for row in page.data {
                append(row)?;
            }
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
    }
    packed.relations.push(Relation {
        name,
        kind: InputKind::Rows(col.into_iter().map(|(_, column)| column).collect()),
        length: packed.bytes.len() - begin,
    });
    Ok(())
}

fn destination_rows(
    path: &str,
    columns: &[DataTableColumn],
    rows: Rows,
) -> Result<Vec<Map<String, Value>>, ShellError> {
    let mut seen = BTreeSet::new();
    let mut ids = Vec::new();
    for label in &rows.columns {
        let matches = columns
            .iter()
            .filter(|column| column.name == *label || column.id.to_string() == *label)
            .collect::<Vec<_>>();
        let [column] = matches.as_slice() else {
            return Err(ShellError::new(
                "invalid_request",
                "Alias SQL columns to unambiguous destination columns.",
                json!({"path": path}),
            ));
        };
        if !seen.insert(column.id) {
            return Err(ShellError::invalid(
                "A SQL result column maps to a duplicate destination.",
            ));
        }
        ids.push(column.id.to_string());
    }
    Ok(rows
        .rows
        .into_iter()
        .map(|values| ids.iter().cloned().zip(values).collect())
        .collect())
}

fn limit(message: &'static str) -> ShellError {
    ShellError::new("sql_limit", message, json!({}))
}
