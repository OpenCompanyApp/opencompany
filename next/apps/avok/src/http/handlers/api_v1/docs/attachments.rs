//! Multipart attachments, authorized downloads and short-lived signed grants.

use laravel::{
    http::{HeaderMap, HeaderValue, Json, Request, StatusCode, UploadedFile, header},
    routing::Params,
    storage::{self, FileResponse},
    str::Uuid,
    time::{Span, Timestamp},
    validation::Valid,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::docs::{DocumentAttachment, Documents},
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{docs::Attachment, workspace_scope::WorkspaceScope},
};

use super::{Authors, JsonPage, Page, resource::timestamp};

/// Route selectors for an attachment collection.
#[derive(Deserialize)]
pub(crate) struct Collection {
    document: String,
}

/// Route selectors for one placement, independent of its Files record ID.
#[derive(Deserialize)]
pub(crate) struct Target {
    workspace: Uuid,
    document: String,
    attachment: String,
}

/// A single uploaded file with the same cap as client config.
#[laravel::input]
#[validate(anyone)]
pub(crate) struct Upload {
    #[validate(required)]
    file: UploadedFile,
}

/// Upload cap from the shared client settings.
pub(crate) use crate::http::handlers::api_v1::client_config::MAX_FILE_SIZE_BYTES;

/// List metadata for a document's readable attachment placements.
pub(crate) async fn index(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Collection>,
    request: Request,
) -> laravel::Result<JsonPage> {
    let page = Page::from_request(&request)?;
    let rows = Documents::for_http(&workspace, &principal)
        .attachments(&path.document)
        .await?;
    let (data, meta) = page.ordered(rows, |row| &row.id)?;
    let authors = Authors::assemble(
        workspace.scope(),
        data.iter().map(|row| row.uploaded_by_id.clone()).collect(),
    )
    .await?;
    Ok(Json(CursorPage {
        data: data
            .into_iter()
            .map(|row| resource(workspace.scope(), row, &authors))
            .collect(),
        meta,
    }))
}

/// Validate multipart input and store one file behind the document placement.
pub(crate) async fn upload(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Collection>,
    settings: laravel::container::Inject<crate::config::files::FileSettings>,
    Valid(input): Valid<Upload>,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let row = Documents::for_http(&workspace, &principal)
        .upload_attachment(&path.document, &input.file, &settings)
        .await?;
    Ok((StatusCode::CREATED, single(workspace.scope(), row).await?))
}

/// Return metadata and the session download URL.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Target>,
) -> laravel::Result<Json<Value>> {
    let file = Documents::for_http(&workspace, &principal)
        .attachment(&path.document, &path.attachment)
        .await?;
    single(workspace.scope(), file.row).await
}

/// Revoke this placement's access and trash its Files record.
pub(crate) async fn remove(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Target>,
) -> laravel::Result<StatusCode> {
    Documents::for_http(&workspace, &principal)
        .delete_attachment(&path.document, &path.attachment)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stream bytes after the caller's current document policy has been evaluated.
pub(crate) async fn download(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Target>,
) -> laravel::Result<(HeaderMap, FileResponse)> {
    let file = Documents::for_http(&workspace, &principal)
        .attachment(&path.document, &path.attachment)
        .await?;
    stream(file)
}

/// Bind a five-minute signed grant to the authorized subject and exact placement.
pub(crate) async fn grant(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Target>,
) -> laravel::Result<Json<Value>> {
    Documents::for_http(&workspace, &principal)
        .attachment(&path.document, &path.attachment)
        .await?;
    let expires = Timestamp::now() + Span::new().minutes(5);
    let url = laravel::url::temporary_signed_route(
        redeem,
        expires,
        [
            ("workspace", path.workspace.to_string()),
            ("document", path.document),
            ("attachment", path.attachment),
            ("actor", principal.id().to_owned()),
        ],
    )?;
    Ok(Json(json!({"url": url, "expires_at": expires.to_string()})))
}

/// Validate the complete URL before using its subject to recheck workspace and document access.
pub(crate) async fn redeem(
    Params(path): Params<Target>,
    request: Request,
) -> laravel::Result<(HeaderMap, FileResponse)> {
    let query = url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
        .collect::<std::collections::BTreeMap<_, _>>();
    if !query.contains_key("expires") || !request.has_valid_signature() {
        return Err(laravel::abort(403));
    }
    let actor = query.get("actor").ok_or_else(|| laravel::abort(403))?;
    let workspace = AuthorizedWorkspace::read_for_human(actor, path.workspace).await?;
    let file = Documents::for_human(&workspace, actor)
        .attachment(&path.document, &path.attachment)
        .await?;
    stream(file)
}

fn stream(file: DocumentAttachment) -> laravel::Result<(HeaderMap, FileResponse)> {
    let mime = if HeaderValue::from_str(&file.row.mime_type).is_ok() {
        file.row.mime_type
    } else {
        "application/octet-stream".into()
    };
    let download = storage::disk(&file.disk)?
        .download(&file.path)?
        .name(file.row.original_name)
        .content_type(mime);
    let headers = HeaderMap::from_iter([
        (
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        ),
        (
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ),
    ]);
    Ok((headers, download))
}

async fn single(scope: &WorkspaceScope, row: Attachment) -> laravel::Result<Json<Value>> {
    let authors = Authors::assemble(scope, vec![row.uploaded_by_id.clone()]).await?;
    Ok(Json(resource(scope, row, &authors)))
}

fn resource(scope: &WorkspaceScope, row: Attachment, authors: &Authors) -> Value {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    let document = utf8_percent_encode(&row.document_id, NON_ALPHANUMERIC);
    let attachment = utf8_percent_encode(&row.id, NON_ALPHANUMERIC);
    let download = format!(
        "/api/v1/workspaces/{}/documents/{document}/attachments/{attachment}/download",
        scope.id()
    );
    json!({
        "id": row.id, "document_id": row.document_id, "name": row.original_name,
        "mime_type": row.mime_type, "size_bytes": row.size, "download_url": download,
        "uploaded_by": authors.get(&row.uploaded_by_id), "created_at": timestamp(row.created_at)
    })
}
