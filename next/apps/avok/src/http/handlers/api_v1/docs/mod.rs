//! HTTP adapters for the Docs OpenAPI area.

pub(crate) mod attachments;
mod pagination;
mod resource;

use laravel::{
    http::{Json, Request, Response, StatusCode},
    routing::Params,
    validation::InvalidInput,
};
use serde::Deserialize;
use serde_json::Value;

use crate::{
    domains::docs::{Documents, Save, optional_length},
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{docs::Comment, workspace_scope::WorkspaceScope},
};

use pagination::Page;
use resource::Authors;

/// Named route parameters. The workspace extractor independently checks tenancy.
#[derive(Deserialize)]
pub(crate) struct Target {
    document: String,
    comment: Option<String>,
    version: Option<String>,
}

impl Target {
    fn comment(&self) -> laravel::Result<&str> {
        self.comment.as_deref().ok_or_else(|| laravel::abort(404))
    }

    fn version(&self) -> laravel::Result<&str> {
        self.version.as_deref().ok_or_else(|| laravel::abort(404))
    }
}

type JsonPage = Json<CursorPage<Value>>;

/// List readable documents and folders with optional parent and trash filters.
pub(crate) async fn index(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<JsonPage> {
    let page = Page::from_request(&request)?;
    let parent = page.fields.get("parent_id").map(String::as_str);
    optional_length("parent_id", parent, 1, 255)?;
    let trashed = match page.fields.get("state").map(String::as_str) {
        None | Some("active") => false,
        Some("trashed") => true,
        _ => {
            return Err(InvalidInput::new()
                .with("state", "Choose active or trashed.")
                .into());
        }
    };
    let docs = Documents::for_http(&workspace, &principal);
    let rows = docs.list(parent, trashed).await?;
    summarize(workspace.scope(), page.ordered(rows, |doc| &doc.id)?).await
}

/// Return readable indexed and literal matches through the existing cursor contract.
pub(crate) async fn search(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<JsonPage> {
    let page = Page::from_request(&request)?;
    let query = page
        .fields
        .get("query")
        .map(String::as_str)
        .unwrap_or_default();
    let docs = Documents::for_http(&workspace, &principal);
    let rows = docs.search(query).await?;
    summarize(workspace.scope(), page.slice(rows, |doc| &doc.id)?).await
}

async fn summarize(
    scope: &WorkspaceScope,
    (data, meta): (
        Vec<crate::models::docs::DocumentHeader>,
        crate::http::api_v1::CursorMeta,
    ),
) -> laravel::Result<JsonPage> {
    let authors = Authors::assemble(
        scope,
        data.iter().map(|doc| doc.author_id.clone()).collect(),
    )
    .await?;
    Ok(Json(CursorPage {
        data: data
            .iter()
            .map(|row| resource::summary(row, &authors))
            .collect(),
        meta,
    }))
}

/// Return readable active content and its version precondition.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
) -> laravel::Result<Response> {
    let row = Documents::for_http(&workspace, &principal)
        .read(&target.document)
        .await?;
    resource::document(workspace.scope(), row, StatusCode::OK).await
}

/// Create at an authorized destination and project the initial revision.
pub(crate) async fn store(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Response> {
    let row = Documents::for_http(&workspace, &principal)
        .create(input(&request)?)
        .await?;
    resource::document(workspace.scope(), row, StatusCode::CREATED).await
}

/// Edit or move a document under its content precondition.
pub(crate) async fn patch(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<Response> {
    let saved = Documents::for_http(&workspace, &principal)
        .edit(&target.document, input(&request)?, base(&request)?)
        .await?;
    save_response(workspace.scope(), saved).await
}

/// Move the active subtree into trash as one transaction.
pub(crate) async fn trash(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
    headers: laravel::http::HeaderMap,
) -> laravel::Result<axum::response::Response> {
    use crate::domains::work::trash::{Area, Target};
    super::work::trash_response(
        &workspace,
        &principal,
        Target {
            area: Area::Documents,
            id: &target.document,
            table: None,
        },
        &headers,
    )
    .await
}

/// Restore the selected trash batch in its original location.
pub(crate) async fn restore(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
) -> laravel::Result<Response> {
    let row = Documents::for_http(&workspace, &principal)
        .restore(&target.document)
        .await?;
    resource::document(workspace.scope(), row, StatusCode::OK).await
}

/// List saved versions newest first.
pub(crate) async fn versions(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<JsonPage> {
    let page = Page::from_request(&request)?;
    let rows = Documents::for_http(&workspace, &principal)
        .versions(&target.document)
        .await?;
    let (data, meta) = page.slice(rows, |version| &version.id)?;
    let authors = Authors::assemble(
        workspace.scope(),
        data.iter().map(|row| row.author_id.clone()).collect(),
    )
    .await?;
    Ok(Json(CursorPage {
        data: data
            .into_iter()
            .map(|row| resource::version(row, &authors))
            .collect(),
        meta,
    }))
}

/// Read the snapshot from the same authorized parent document.
pub(crate) async fn version(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
) -> laravel::Result<Json<Value>> {
    let row = Documents::for_http(&workspace, &principal)
        .version(&target.document, target.version()?)
        .await?;
    let authors = Authors::assemble(workspace.scope(), vec![row.author_id.clone()]).await?;
    Ok(Json(resource::version(row, &authors)))
}

/// Restore a snapshot without permitting an unguarded overwrite.
pub(crate) async fn restore_version(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<Response> {
    let saved = Documents::for_http(&workspace, &principal)
        .restore_version(&target.document, target.version()?, base(&request)?)
        .await?;
    save_response(workspace.scope(), saved).await
}

async fn save_response(scope: &WorkspaceScope, save: Save) -> laravel::Result<Response> {
    match save {
        Save::Saved(row) => resource::document(scope, row, StatusCode::OK).await,
        Save::Conflict {
            current,
            missing_base,
        } => {
            let status = if missing_base {
                StatusCode::PRECONDITION_REQUIRED
            } else {
                StatusCode::PRECONDITION_FAILED
            };
            resource::document(scope, current, status).await
        }
    }
}

/// Parse exactly one strong content ETag. The domain performs the comparison.
fn base(request: &Request) -> laravel::Result<Option<&str>> {
    let Some(header) = request.header("if-match") else {
        return Ok(None);
    };
    header
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .filter(|value| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .map(Some)
        .ok_or_else(|| {
            InvalidInput::new()
                .with(
                    "if_match",
                    "Supply the strong ETag returned for this document.",
                )
                .into()
        })
}

/// List comments and replies for a readable active document.
pub(crate) async fn comments(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<JsonPage> {
    let page = Page::from_request(&request)?;
    let rows = Documents::for_http(&workspace, &principal)
        .comments(&target.document)
        .await?;
    let (data, meta) = page.ordered(rows, |comment| &comment.id)?;
    let authors = comment_authors(workspace.scope(), &data).await?;
    Ok(Json(CursorPage {
        data: data
            .into_iter()
            .map(|row| resource::comment(row, &authors))
            .collect(),
        meta,
    }))
}

/// Add a comment or reply through the document policy.
pub(crate) async fn create_comment(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let row = Documents::for_http(&workspace, &principal)
        .create_comment(&target.document, input(&request)?)
        .await?;
    Ok((
        StatusCode::CREATED,
        comment_resource(workspace.scope(), row).await?,
    ))
}

/// Read a comment from its own document.
pub(crate) async fn comment(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
) -> laravel::Result<Json<Value>> {
    let row = Documents::for_http(&workspace, &principal)
        .comment(&target.document, target.comment()?)
        .await?;
    comment_resource(workspace.scope(), row).await
}

/// Update text or the resolution state of a manageable comment.
pub(crate) async fn update_comment(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    let row = Documents::for_http(&workspace, &principal)
        .edit_comment(&target.document, target.comment()?, input(&request)?)
        .await?;
    comment_resource(workspace.scope(), row).await
}

/// Delete a comment after checking ownership or editor authority.
pub(crate) async fn delete_comment(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
) -> laravel::Result<StatusCode> {
    Documents::for_http(&workspace, &principal)
        .delete_comment(&target.document, target.comment()?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn comment_resource(scope: &WorkspaceScope, row: Comment) -> laravel::Result<Json<Value>> {
    let authors = comment_authors(scope, std::slice::from_ref(&row)).await?;
    Ok(Json(resource::comment(row, &authors)))
}

async fn comment_authors(scope: &WorkspaceScope, comments: &[Comment]) -> laravel::Result<Authors> {
    let mut ids = Vec::with_capacity(comments.len() * 2);
    for row in comments {
        ids.push(row.author_id.clone());
        ids.extend(row.resolved_by_id.clone());
    }
    Authors::assemble(scope, ids).await
}

/// Decode the spec shape while preserving the distinction between null and omitted.
fn input<T: serde::de::DeserializeOwned>(request: &Request) -> laravel::Result<T> {
    let invalid = || InvalidInput::new().with("body", "Supply the documented JSON object.");
    let input: Value = request.json().map_err(|_| invalid())?;
    if !input.is_object() {
        return Err(invalid().into());
    }
    serde_json::from_value(input).map_err(|_| invalid().into())
}
