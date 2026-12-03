//! HTTP transport for Files metadata, binary downloads, trash and workspace disks.

use axum::extract::{OriginalUri, Query, rejection::QueryRejection};
use laravel::{
    container::Inject,
    http::{
        Download, HeaderMap, HeaderValue, Json, NoContent, Request, Response, StatusCode,
        UploadedFile, header,
    },
    routing::Params,
    time::{SignedDuration, Timestamp},
    validation::Valid,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use subtle::ConstantTimeEq;

use crate::{
    config::files::FileSettings,
    domains::{
        events::EventLog,
        files::{self as service, FilePatch, Upload, disks, trash},
    },
    http::{
        api_v1::{
            CursorMeta, CursorPage, CursorQuery, ErrorCode, download_grant, download_grant_actor,
            problem,
        },
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{
        files::{self as rows, Filters, WorkspaceFile},
        tables_lists_page::{Page, PageRequest},
        workspace_scope::WorkspaceScope,
        workspaces::{self, WorkspaceDisk},
    },
};

use super::{digest, invalid, pagination, person, read_query, replay, replay_response, uuid};

type Body = Json<Map<String, Value>>;
type Created = (StatusCode, Json<Value>);
type FileDownload = ([(header::HeaderName, &'static str); 2], Download);

#[derive(Deserialize)]
pub(crate) struct FilePath {
    workspace: String,
    file: String,
}

#[derive(Deserialize)]
pub(crate) struct DiskPath {
    disk: String,
}

#[derive(Deserialize)]
pub(crate) struct SignedPath {
    tenant: String,
    file: String,
    version: String,
}

#[derive(Deserialize)]
pub(crate) struct ListFiles {
    cursor: Option<String>,
    limit: Option<u32>,
    scope: Option<String>,
    folder_id: Option<String>,
    disk_id: Option<String>,
    kind: Option<String>,
    search: Option<String>,
    mime_type: Option<String>,
}

fn validate_optional<'a>(
    field: &str,
    value: Option<&'a str>,
    max: usize,
) -> laravel::Result<Option<&'a str>> {
    if value
        .is_some_and(|text| text.is_empty() || text.chars().count() > max || text.contains('\0'))
    {
        return Err(invalid(
            field,
            "Supply a non-empty string within the field length limit.",
        ));
    }
    Ok(value)
}

fn optional<'a>(
    input: &'a Map<String, Value>,
    field: &str,
    max: usize,
) -> laravel::Result<Option<&'a str>> {
    match input.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => validate_optional(
            field,
            Some(
                value
                    .as_str()
                    .ok_or_else(|| invalid(field, "Supply a string."))?,
            ),
            max,
        ),
    }
}

fn required<'a>(input: &'a Map<String, Value>, field: &str) -> laravel::Result<&'a str> {
    optional(input, field, 255)?.ok_or_else(|| invalid(field, "This field is required."))
}

fn id_page(query: &CursorQuery) -> laravel::Result<PageRequest<String, String>> {
    let page = PageRequest::parse(query.validated_limit()?, query.cursor.as_deref())?;
    page.check_cursor(|key: &Option<String>, id: &String| {
        key.as_ref() == Some(id) && service::valid_id(id)
    })?;
    Ok(page)
}

fn page_meta<T>(page: &Page<T>) -> CursorMeta {
    CursorMeta {
        has_more: page.next.is_some(),
        next_cursor: page.next.clone(),
        prev_cursor: page.previous.clone(),
    }
}

async fn resource(scope: &WorkspaceScope, row: WorkspaceFile) -> laravel::Result<Value> {
    let owner = workspaces::participant(scope, &row.owner_id)
        .await?
        .map(person);
    let count = if row.is_folder {
        Some(rows::child_count(scope, &row.id).await?)
    } else {
        None
    };
    let download = if row.is_folder {
        None
    } else {
        let url = laravel::url::route(
            download_file,
            [
                ("workspace", scope.id().to_string()),
                ("file", row.id.clone()),
            ],
        )?;
        Some(url::Url::parse(&url)?.path().to_owned())
    };
    Ok(json!({
        "id": row.id, "name": row.name, "description": row.description,
        "kind": if row.is_folder { "folder" } else { "file" },
        "folder_id": row.parent_id, "disk_id": row.workspace_disk_id,
        "mime_type": row.mime_type.filter(|_| !row.is_folder), "size_bytes": row.size.filter(|_| !row.is_folder),
        "child_count": count, "owner": owner,
        "created_at": row.created_at.map(|time| time.to_string()),
        "updated_at": row.updated_at.map(|time| time.to_string()),
        "download_url": download,
    }))
}

/// Browse a folder or search the workspace. Explicit selectors must resolve first.
pub(crate) async fn list_files(
    workspace: AuthorizedWorkspace,
    input: Result<Query<ListFiles>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let scope = workspace.scope();
    let input = read_query(input)?;
    let folder = validate_optional("folder_id", input.folder_id.as_deref(), 255)?;
    let disk = validate_optional("disk_id", input.disk_id.as_deref(), 255)?;
    let parent = match input.scope.as_deref().unwrap_or("directory") {
        "directory" => Some(folder),
        "workspace" if folder.is_none() => None,
        "workspace" => {
            return Err(invalid(
                "folder_id",
                "A folder is only accepted for directory browsing.",
            ));
        }
        _ => return Err(invalid("scope", "Select directory or workspace.")),
    };
    let kind = match input.kind.as_deref() {
        Some("file") => Some(false),
        Some("folder") => Some(true),
        None => None,
        _ => return Err(invalid("kind", "Select file or folder.")),
    };
    service::destination(scope, folder, disk).await?;
    let filters = Filters {
        parent,
        disk,
        folder: kind,
        search: validate_optional("search", input.search.as_deref(), 255)?,
        mime: validate_optional("mime_type", input.mime_type.as_deref(), 255)?,
    };
    let request = id_page(&CursorQuery {
        cursor: input.cursor,
        limit: input.limit,
    })?;
    let page = rows::page_files(scope, filters, request).await?;
    let meta = page_meta(&page);
    let mut data = Vec::new();
    for row in page.data {
        data.push(resource(scope, row).await?);
    }
    Ok(Json(CursorPage { data, meta }))
}

/// Fetch one live item, including folder metadata.
pub(crate) async fn get_file(
    workspace: AuthorizedWorkspace,
    Params(path): Params<FilePath>,
) -> laravel::Result<Json<Value>> {
    let scope = workspace.scope();
    Ok(Json(
        resource(scope, service::item(scope, &path.file, None).await?).await?,
    ))
}

#[laravel::input]
#[validate(anyone)]
pub(crate) struct FileUpload {
    #[validate(required)]
    file: UploadedFile,
    folder_id: Option<String>,
    disk_id: Option<String>,
}

/// Authorize the destination then commit a File, immutable version and replay receipt.
pub(crate) async fn upload_file(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    settings: Inject<FileSettings>,
    headers: HeaderMap,
    OriginalUri(path): OriginalUri,
    Valid(input): Valid<FileUpload>,
) -> laravel::Result<Created> {
    let scope = workspace.scope();
    let folder = validate_optional("folder_id", input.folder_id.as_deref(), 255)?;
    let disk = validate_optional("disk_id", input.disk_id.as_deref(), 255)?;
    service::destination(scope, folder, disk).await?;
    if input.file.size() > settings.max_upload_bytes as u64 {
        return Err(problem(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::PayloadTooLarge,
            "The file exceeds the installation upload limit.",
        ));
    }
    let bytes = input.file.bytes().await?;
    let name = input.file.client_name();
    service::validate_name(name)?;
    let mime = upload_mime(input.file.content_type(), &bytes);
    let payload = json!({"file": {"sha256": digest(&bytes), "name": name, "media_type": mime}, "folder_id": folder, "disk_id": disk});
    let mut staged = None;
    let result = replay(
        &headers,
        &path,
        &workspace,
        &actor,
        StatusCode::CREATED,
        &payload,
        async {
            let row = service::upload(
                scope,
                &settings,
                Upload {
                    owner: actor.id(),
                    folder,
                    disk,
                    name,
                    mime,
                    bytes: &bytes,
                },
                &mut staged,
            )
            .await?;
            resource(scope, row).await
        },
    )
    .await;
    if result.is_err()
        && let Some(object) = staged
    {
        object.discard().await;
    }
    Ok((StatusCode::CREATED, Json(result?)))
}

/// Keep the framework's byte-detected media type. For formats it does not
/// recognize, allow UTF-8 text previews without trusting the client header.
fn upload_mime<'a>(detected: Option<&'a str>, bytes: &[u8]) -> &'a str {
    if let Some(media) =
        detected.filter(|value| value.len() <= 255 && HeaderValue::from_str(value).is_ok())
    {
        return media;
    }
    if !bytes.is_empty()
        && !bytes
            .iter()
            .any(|&byte| byte.is_ascii_control() && !matches!(byte, b'\t' | b'\r' | b'\n'))
        && std::str::from_utf8(bytes).is_ok()
    {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}

/// Create or return the existing folder using the same workspace slot.
pub(crate) async fn create_folder(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    headers: HeaderMap,
    OriginalUri(path): OriginalUri,
    Json(input): Body,
) -> laravel::Result<Created> {
    let scope = workspace.scope();
    let name = required(&input, "name")?;
    let folder = optional(&input, "folder_id", 255)?;
    let disk = optional(&input, "disk_id", 255)?;
    service::validate_name(name)?;
    service::destination(scope, folder, disk).await?;
    let (status, response) = replay_response(&headers, &path, &workspace, &actor, &input, async {
        let folder = service::create_folder(scope, actor.id(), name, folder, disk).await?;
        let status = if folder.created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        };
        Ok((status, resource(scope, folder.row).await?))
    })
    .await?;
    Ok((status, Json(response)))
}

/// Update a name, description or parent, without altering the object's bytes.
pub(crate) async fn update_file(
    workspace: AuthorizedWorkspace,
    Params(path): Params<FilePath>,
    Json(input): Body,
) -> laravel::Result<Json<Value>> {
    let scope = workspace.scope();
    let name = input
        .contains_key("name")
        .then(|| required(&input, "name"))
        .transpose()?;
    let parent = input
        .contains_key("folder_id")
        .then(|| optional(&input, "folder_id", 255))
        .transpose()?;
    let description = input
        .get("description")
        .map(|value| match value {
            Value::Null => Ok(None),
            value => value
                .as_str()
                .filter(|text| !text.contains('\0'))
                .map(Some)
                .ok_or_else(|| invalid("description", "Supply a string or null.")),
        })
        .transpose()?;
    let row = service::update_metadata(
        scope,
        &path.file,
        FilePatch {
            name,
            parent,
            description,
        },
    )
    .await?;
    Ok(Json(resource(scope, row).await?))
}

/// Copy private bytes to an independent file/version, once per idempotency key.
pub(crate) async fn copy_file(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    settings: Inject<FileSettings>,
    Params(file): Params<FilePath>,
    headers: HeaderMap,
    OriginalUri(path): OriginalUri,
    Json(input): Body,
) -> laravel::Result<Created> {
    let scope = workspace.scope();
    let name = optional(&input, "name", 255)?;
    let folder = optional(&input, "folder_id", 255)?;
    if let Some(name) = name {
        service::validate_name(name)?;
    }
    service::item(scope, &file.file, Some(false)).await?;
    service::destination(scope, folder, None).await?;
    let mut staged = None;
    let result = replay(
        &headers,
        &path,
        &workspace,
        &actor,
        StatusCode::CREATED,
        &input,
        async {
            resource(
                scope,
                service::copy(scope, &settings, &file.file, folder, name, &mut staged).await?,
            )
            .await
        },
    )
    .await;
    if result.is_err()
        && let Some(object) = staged
    {
        object.discard().await;
    }
    Ok((StatusCode::CREATED, Json(result?)))
}

fn attachment(row: WorkspaceFile, bytes: Vec<u8>) -> FileDownload {
    let mime = row
        .mime_type
        .filter(|value| HeaderValue::from_str(value).is_ok())
        .unwrap_or_else(|| "application/octet-stream".to_owned());
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Download::new(row.name.replace(['/', '\\'], "_"), bytes).content_type(mime),
    )
}

/// Serve private content after the workspace and visible File are resolved.
pub(crate) async fn download_file(
    workspace: AuthorizedWorkspace,
    settings: Inject<FileSettings>,
    Params(path): Params<FilePath>,
) -> laravel::Result<FileDownload> {
    let scope = workspace.scope();
    let row = service::item(scope, &path.file, Some(false)).await?;
    let bytes = service::contents(scope, &settings, &row).await?;
    Ok(attachment(row, bytes))
}

/// Issue a capability for the exact authorized bytes. POST owns no state
/// mutation, so a read-only principal may request a link to a readable file.
pub(crate) async fn download_url(
    actor: Principal,
    settings: Inject<FileSettings>,
    Params(path): Params<FilePath>,
) -> laravel::Result<Response> {
    let workspace = AuthorizedWorkspace::read(&actor, uuid(&path.workspace)?).await?;
    let scope = workspace.scope();
    let row = service::item(scope, &path.file, Some(false)).await?;
    let version = service::content_hash(service::contents(scope, &settings, &row).await?);
    download_grant(
        redeem_download,
        [
            ("tenant", scope.id().to_string()),
            ("file", row.id),
            ("version", version),
            ("actor", actor.id().to_owned()),
        ],
    )
}

/// Verify signature and expiry before looking up any tenant data. Read and
/// verify the same bytes so an external overwrite cannot change the response.
pub(crate) async fn redeem_download(
    Params(path): Params<SignedPath>,
    settings: Inject<FileSettings>,
    request: Request,
) -> laravel::Result<FileDownload> {
    let actor = download_grant_actor(&request)?;
    let workspace = AuthorizedWorkspace::read_for_human(&actor, uuid(&path.tenant)?).await?;
    let scope = workspace.scope();
    let row = service::item(scope, &path.file, Some(false)).await?;
    let bytes = service::contents(scope, &settings, &row).await?;
    if !bool::from(
        service::content_hash(&bytes)
            .as_bytes()
            .ct_eq(path.version.as_bytes()),
    ) {
        return Err(laravel::abort(404));
    }
    Ok(attachment(row, bytes))
}

/// List only independent trash roots, without exposing content or download links.
pub(crate) async fn list_trash(
    workspace: AuthorizedWorkspace,
    input: Result<Query<CursorQuery>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let scope = workspace.scope();
    let query = read_query(input)?;
    let roots = rows::items(scope, Filters::default(), true)
        .await?
        .into_iter()
        .filter(trash::is_root)
        .collect();
    let page = pagination::page(
        roots,
        &query,
        |row| row.id.clone(),
        |id| service::valid_id(id),
    )?;
    let mut data = Vec::new();
    let cutoff = Timestamp::now().checked_sub(SignedDuration::from_secs(30 * 86_400))?;
    let requires_review = crate::domains::work::purge::requires_approval(&workspace);
    for row in page.data {
        let active =
            crate::domains::work::purge::active_file(scope, row.purge_approval_id.as_deref())
                .await?;
        let started = row.purge_started_at.is_some();
        data.push(json!({
            "id": row.id, "name": trash::original_name(&row).unwrap_or(&row.name),
            "deleted_at": row.deleted_at.map(|time| time.to_string()),
            "purge_in_progress": started,
            "expired_awaiting_purge_approval": !started && requires_review && row.deleted_at.is_some_and(|at| at <= cutoff),
            "purge_approval_id": active.map(|approval| approval.id),
        }));
    }
    Ok(Json(CursorPage {
        data,
        meta: page.meta,
    }))
}

/// Apply the workspace delete preset and move the live subtree to trash.
pub(crate) async fn trash_file(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    log: Inject<EventLog>,
    Params(path): Params<FilePath>,
) -> laravel::Result<NoContent> {
    let scope = workspace.scope();
    service::item(scope, &path.file, None).await?;
    trash::gate(
        &workspace,
        &actor,
        &path.file,
        "delete",
        opencompany_authz::policy::ActionClass::Delete,
    )
    .await?;
    trash::move_to_trash(scope, &log, actor.id(), &path.file).await?;
    Ok(NoContent)
}

/// Restore a single trash batch after authorization.
pub(crate) async fn restore_file(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    log: Inject<EventLog>,
    Params(path): Params<FilePath>,
) -> laravel::Result<NoContent> {
    let scope = workspace.scope();
    trash::root(scope, &path.file).await?;
    trash::gate(
        &workspace,
        &actor,
        &path.file,
        "restore",
        opencompany_authz::policy::ActionClass::ReversibleEdit,
    )
    .await?;
    trash::restore(scope, &log, actor.id(), &path.file).await?;
    Ok(NoContent)
}

/// Return the Work decision or remove the exact trash batch in Personal.
pub(crate) async fn purge_file(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    Params(path): Params<FilePath>,
    headers: laravel::http::HeaderMap,
) -> laravel::Result<axum::response::Response> {
    use axum::response::IntoResponse;
    let (status, body) = crate::domains::work::purge::request_file(
        &workspace,
        &actor,
        &path.file,
        super::super::work::key(&headers)?,
    )
    .await?;
    if status == 204 {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Ok((StatusCode::ACCEPTED, axum::Json(body)).into_response())
}

/// Disk mutation additionally requires the shared settings capability.
fn disk_admin(
    workspace: &AuthorizedWorkspace,
    actor: &Principal,
    disk: Option<&str>,
) -> laravel::Result<()> {
    use opencompany_authz::{
        Effect, Request,
        facts::{Resource, ResourceKind},
    };
    actor.require_scope("settings.update")?;
    let mut facts = workspace.facts().clone();
    if let Some(id) = disk {
        facts.resource = Some(Resource {
            id: id.into(),
            workspace_id: Some(workspace.scope().id().to_string()),
            kind: ResourceKind::Unknown,
        });
    }
    let decision = opencompany_authz::decide(
        &Request {
            actor: Some(actor.id().into()),
            workspace: Some(workspace.scope().id().to_string()),
            action: "settings.update".into(),
            ..Default::default()
        },
        &facts,
    );
    if decision.effect != Effect::Allow {
        return Err(problem(
            StatusCode::FORBIDDEN,
            ErrorCode::AuthorizationReason(decision.reason_code.into()),
            decision.reason,
        ));
    }
    Ok(())
}

async fn disk_resource(scope: &WorkspaceScope, row: WorkspaceDisk) -> laravel::Result<Value> {
    let file_count = rows::disk_count(scope, &row.id, false).await?;
    Ok(json!({
        "id": row.id, "name": row.name, "driver": row.driver, "is_default": row.is_default,
        "enabled": row.enabled, "file_count": file_count,
        "created_at": row.created_at.map(|time| time.to_string()),
    }))
}

/// List configured disk summaries with credentials omitted.
pub(crate) async fn list_disks(
    workspace: AuthorizedWorkspace,
    input: Result<Query<CursorQuery>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let scope = workspace.scope();
    let page = rows::page_disks(scope, id_page(&read_query(input)?)?).await?;
    let meta = page_meta(&page);
    let mut data = Vec::new();
    for row in page.data {
        data.push(disk_resource(scope, row).await?);
    }
    Ok(Json(CursorPage { data, meta }))
}

/// Return the safe, scoped summary of a selected disk.
pub(crate) async fn get_disk(
    workspace: AuthorizedWorkspace,
    Params(path): Params<DiskPath>,
) -> laravel::Result<Json<Value>> {
    let scope = workspace.scope();
    Ok(Json(
        disk_resource(scope, disks::disk(scope, &path.disk).await?).await?,
    ))
}

/// Create one private workspace disk and record the idempotent response.
pub(crate) async fn create_disk(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    settings: Inject<FileSettings>,
    headers: HeaderMap,
    OriginalUri(path): OriginalUri,
    Json(input): Body,
) -> laravel::Result<Created> {
    disk_admin(&workspace, &actor, None)?;
    let scope = workspace.scope();
    let name = required(&input, "name")?;
    let driver = required(&input, "driver")?;
    let config = disks::options(input.get("config"))?;
    let response = replay(
        &headers,
        &path,
        &workspace,
        &actor,
        StatusCode::CREATED,
        &input,
        async {
            disk_resource(
                scope,
                disks::create_disk(scope, &settings, name, driver, &config).await?,
            )
            .await
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(response)))
}

/// Merge write-only configuration or update the display name and eligibility.
pub(crate) async fn update_disk(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    settings: Inject<FileSettings>,
    Params(path): Params<DiskPath>,
    Json(input): Body,
) -> laravel::Result<Json<Value>> {
    let scope = workspace.scope();
    disks::disk(scope, &path.disk).await?;
    disk_admin(&workspace, &actor, Some(&path.disk))?;
    let name = input
        .contains_key("name")
        .then(|| required(&input, "name"))
        .transpose()?;
    let enabled = input
        .get("enabled")
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| invalid("enabled", "Supply a boolean."))
        })
        .transpose()?;
    let config = input
        .get("config")
        .map(|value| disks::options(Some(value)))
        .transpose()?;
    Ok(Json(
        disk_resource(
            scope,
            disks::update_disk(scope, &settings, &path.disk, name, enabled, config).await?,
        )
        .await?,
    ))
}

/// Remove a disk with no retained file references.
pub(crate) async fn delete_disk(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    Params(path): Params<DiskPath>,
) -> laravel::Result<NoContent> {
    let scope = workspace.scope();
    disks::disk(scope, &path.disk).await?;
    disk_admin(&workspace, &actor, Some(&path.disk))?;
    disks::remove_disk(scope, &path.disk).await?;
    Ok(NoContent)
}

/// Switch the workspace default to an enabled disk.
pub(crate) async fn make_default(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    Params(path): Params<DiskPath>,
) -> laravel::Result<NoContent> {
    let scope = workspace.scope();
    disks::disk(scope, &path.disk).await?;
    disk_admin(&workspace, &actor, Some(&path.disk))?;
    disks::make_default(scope, &path.disk).await?;
    Ok(NoContent)
}

/// Test only the selected tenant disk after checking settings authorization.
pub(crate) async fn test_disk(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    settings: Inject<FileSettings>,
    Params(path): Params<DiskPath>,
) -> laravel::Result<NoContent> {
    let row = disks::disk(workspace.scope(), &path.disk).await?;
    disk_admin(&workspace, &actor, Some(&path.disk))?;
    disks::test(&settings, &row).await?;
    Ok(NoContent)
}

#[cfg(test)]
mod mime_tests {
    use super::upload_mime;

    /// Plain uploads can be previewed, while unrecognized binary bytes and
    /// valid UTF-8 containing binary control characters stay opaque.
    #[test]
    fn upload_fallback_recognizes_text_without_promoting_binary() {
        assert_eq!(
            upload_mime(None, "Résumé\t2026\r\n".as_bytes()),
            "text/plain"
        );
        assert_eq!(upload_mime(None, b"notes\0"), "application/octet-stream");
        assert_eq!(upload_mime(None, &[0xff]), "application/octet-stream");
        assert_eq!(
            upload_mime(Some("application/pdf"), b"%PDF-1.7"),
            "application/pdf"
        );
    }
}
