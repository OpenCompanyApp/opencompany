//! Table export capabilities, streamed attachments and multipart imports.

use axum::body::Body;
use futures_util::stream;
use laravel::{
    Result,
    http::{Request, Response, StatusCode, UploadedFile},
    str::Uuid,
    time::{Timestamp, ToSpan},
};
use laravel_core::context::Context;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    Path, query_fields, replay, response,
    tables::{column_resource, row_resource, table_resource},
    uuid,
};
use crate::{
    domains::{
        events::EventLog,
        tables_lists::{
            Editor, invalid, rows,
            transfer::{self, Format},
        },
    },
    http::{
        api_v1::{ErrorCode, problem},
        auth::{AuthorizedWorkspace, Principal},
        handlers::api_v1::client_config::MAX_FILE_SIZE_BYTES,
    },
    models::{
        tables::{DataTableColumn, repository},
        workspace_scope::WorkspaceScope,
    },
};

#[laravel::input]
#[validate(anyone)]
struct Upload {
    format: String,
    file: UploadedFile,
}

/// Validate the workspace and table before reading an upload into memory.
pub(crate) async fn import(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<super::Body> {
    let upload: Upload = request.validate().await?;
    let format = Format::parse(&upload.format)?;
    let table = uuid(&path, "table")?;
    let scope = workspace.scope();
    repository::live_table(scope, table).await?;
    if upload.file.size() > MAX_FILE_SIZE_BYTES {
        return Err(problem(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::PayloadTooLarge,
            "The table upload is too large.",
        ));
    }
    let bytes = upload
        .file
        .bytes()
        .await
        .map_err(|_| invalid("file", "The file could not be read."))?;
    let payload = json!({
        "format": format.extension(),
        "file": {
            "sha256": hex::encode(Sha256::digest(&bytes)),
            "name": upload.file.client_name(),
            "media_type": upload.file.client_content_type(),
        },
    });
    let log = laravel::resolve::<EventLog>().await?;
    replay::command(scope, principal.id(), &request, &payload, || {
        Box::pin(async {
            let count = rows::import_rows(
                &Editor::human(&workspace, principal.id(), &log),
                table,
                format,
                &bytes,
            )
            .await?;
            Ok(response(json!({"imported_count": count})))
        })
    })
    .await
}

pub(crate) async fn download(
    workspace: AuthorizedWorkspace,
    path: Path,
    request: Request,
) -> Result<Response> {
    let format = query_format(&request)?;
    attachment(*workspace.scope(), uuid(&path, "table")?, format).await
}

/// A read operation on POST so viewer accounts can also export. The returned
/// credential expires in five minutes and binds the exact table and format.
pub(crate) async fn issue_url(
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Response> {
    let workspace_id = uuid(&path, "workspace")?;
    let workspace = AuthorizedWorkspace::read(&principal, workspace_id).await?;
    let table = uuid(&path, "table")?;
    let body: Value = request.json()?;
    let format = Format::parse(
        body.get("format")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    )?;
    repository::live_table(workspace.scope(), table).await?;
    let expires = Timestamp::now().checked_add(5.minutes())?;
    let url = laravel::url::temporary_signed_route(
        redeem,
        expires,
        [
            ("workspace", workspace_id.to_string()),
            ("table", table.to_string()),
            ("format", format.extension().to_owned()),
            ("actor", principal.id().to_owned()),
        ],
    )?;
    Ok(Response::new(laravel::http::Json(
        json!({"url": url, "expires_at": expires.to_string()}),
    ))
    .with_header("cache-control", "private, no-store"))
}

/// Verify the original signed query before looking up current issuer access.
pub(crate) async fn redeem(path: Path, request: Request) -> Result<Response> {
    if !request.has_valid_signature() {
        return Err(laravel::abort(403));
    }
    let query = query_fields(&request);
    let actor = query.get("actor").ok_or_else(|| laravel::abort(404))?;
    let format = query_format(&request)?;
    let workspace = AuthorizedWorkspace::read_for_human(actor, uuid(&path, "workspace")?).await?;
    attachment(*workspace.scope(), uuid(&path, "table")?, format).await
}

fn query_format(request: &Request) -> Result<Format> {
    Format::parse(
        query_fields(request)
            .get("format")
            .map_or("", String::as_str),
    )
}

struct Export {
    context: Context,
    scope: WorkspaceScope,
    table: Uuid,
    format: Format,
    columns: Vec<DataTableColumn>,
    after: Option<Uuid>,
    prefix: Option<Vec<u8>>,
    done: bool,
}

/// Resolve metadata before returning headers. Stream only bounded batches
/// afterward, bringing the request's scoped application context to each read.
async fn attachment(scope: WorkspaceScope, id: Uuid, format: Format) -> Result<Response> {
    let table = repository::live_table(&scope, id).await?;
    let name = table.name.replace(['/', '\\', '\r', '\n'], "_");
    let file = format!("{name}.{}", format.extension());
    let columns = repository::columns(&scope, id).await?;
    let prefix = match format {
        Format::Csv => {
            transfer::csv_bytes([columns.iter().map(|column| column.name.clone()).collect()])?
        }
        Format::Json => {
            let column_resources = repository::columns(&scope, id)
                .await?
                .into_iter()
                .map(column_resource)
                .collect::<Vec<_>>();
            format!(
                "{{\"table\":{},\"columns\":{},\"rows\":[",
                table_resource(table),
                json!(column_resources)
            )
            .into_bytes()
        }
    };
    let context =
        Context::current().ok_or_else(|| laravel::Error::msg("Missing export context."))?;
    let state = Export {
        context,
        scope,
        table: id,
        format,
        columns,
        after: None,
        prefix: Some(prefix),
        done: false,
    };
    let body = Body::from_stream(stream::try_unfold(state, export_chunk));
    let media = match format {
        Format::Csv => "text/csv",
        Format::Json => "application/json",
    };
    let ascii: String = file
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded = percent_encoding::utf8_percent_encode(&file, percent_encoding::NON_ALPHANUMERIC);
    Ok(Response::new(body)
        .with_header("content-type", media)
        .with_header(
            "content-disposition",
            format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}"),
        )
        .with_header("cache-control", "private, no-store")
        .with_header("referrer-policy", "no-referrer"))
}

async fn export_chunk(mut export: Export) -> std::io::Result<Option<(Vec<u8>, Export)>> {
    if let Some(prefix) = export.prefix.take() {
        return Ok(Some((prefix, export)));
    }
    if export.done {
        return Ok(None);
    }
    let failed = |_| std::io::Error::other("Table export interrupted.");
    let rows = export
        .context
        .clone()
        .scope(repository::rows_after(
            &export.scope,
            export.table,
            export.after,
        ))
        .await
        .map_err(failed)?;
    let initial = export.after.is_none();
    export.done = rows.len() < 100;
    export.after = rows.last().map(|row| row.id);
    let bytes = match export.format {
        Format::Csv => transfer::csv_bytes(rows.into_iter().map(|row| {
            let cells = rows::cells(&row.data);
            export
                .columns
                .iter()
                .map(|column| transfer::csv_cell(cells.get(&column.id.to_string())))
                .collect()
        }))
        .map_err(failed)?,
        Format::Json => {
            let mut bytes = Vec::new();
            for (index, row) in rows.into_iter().enumerate() {
                if index > 0 || !initial {
                    bytes.push(b',');
                }
                serde_json::to_writer(&mut bytes, &row_resource(row))
                    .map_err(|_| std::io::Error::other("Table export interrupted."))?;
            }
            if export.done {
                bytes.extend_from_slice(b"]}");
            }
            bytes
        }
    };
    Ok(Some((bytes, export)))
}
