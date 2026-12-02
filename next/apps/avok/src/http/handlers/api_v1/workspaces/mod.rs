//! Workspace discovery and creation through the account membership boundary.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::{
    http::{Json, Request, StatusCode},
    str::Uuid,
    validation::InvalidInput,
};
use serde::{Deserialize, Serialize};

use super::identity;
use crate::{
    http::{
        api_v1::{CursorMeta, CursorPage, CursorQuery, ErrorCode, problem},
        auth::{AuthorizedWorkspace, Identity, Principal},
    },
    models::global_tables::{self, NewWorkspace, WorkspaceSummary},
};

/// A workspace root whose visibility was checked by AuthorizedWorkspace.
#[derive(Serialize)]
pub(crate) struct Details {
    #[serde(flatten)]
    summary: WorkspaceSummary,
    owner_id: Option<String>,
    preset: &'static str,
    created_at: String,
}

/// Read a single workspace through the already authorized scope.
pub(crate) async fn show(workspace: AuthorizedWorkspace) -> laravel::Result<Json<Details>> {
    let (summary, created_at) = global_tables::workspace_details(workspace.scope()).await?;
    let facts = &workspace.facts().workspace;
    Ok(Json(Details {
        summary,
        owner_id: facts.owner_id.clone(),
        preset: facts.preset.as_str(),
        created_at,
    }))
}

/// Create-editable workspace presentation. Slug is optional and otherwise
/// derived from the validated workspace name.
#[derive(Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkspaceInput {
    name: String,
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    color: Option<String>,
}

/// Provision a verified human's new tenant in one transaction.
pub(crate) async fn store(
    principal: Principal,
    request: Request,
) -> laravel::Result<(StatusCode, Json<WorkspaceSummary>)> {
    let Identity::Human(id) = principal.identity() else {
        return Err(laravel::abort(403));
    };
    principal.require_scope("workspace.create")?;
    let account = global_tables::account(id)
        .await?
        .ok_or_else(|| laravel::abort(401))?;
    if account.verified.is_none() {
        return Err(problem(
            StatusCode::FORBIDDEN,
            ErrorCode::EmailVerificationRequired,
            "Verify your email address to create a workspace.",
        ));
    }
    let input: WorkspaceInput = request.json()?;
    let name = identity::name("name", &input.name, 255)?;
    let slug = input.slug.unwrap_or_else(|| slugify(name));
    if slug.len() > 255
        || slug.split('-').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
    {
        return Err(InvalidInput::new()
            .with("slug", "Use lowercase letters, digits and hyphens.")
            .into());
    }
    let icon = identity::name("icon", input.icon.as_deref().unwrap_or("ph:buildings"), 100)?;
    let color = identity::name("color", input.color.as_deref().unwrap_or("neutral"), 100)?;
    let workspace = global_tables::provision_workspace(
        id,
        NewWorkspace {
            name,
            slug: &slug,
            icon,
            color,
        },
    )
    .await
    .map_err(workspace_conflict)?;
    Ok((StatusCode::CREATED, Json(workspace)))
}

/// Keep Unicode names while deriving an ASCII URL slug compatible with existing conventions.
pub(crate) fn slugify(name: &str) -> String {
    let ascii = deunicode::deunicode(name).to_ascii_lowercase();
    let mut slug = ascii
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    slug.truncate(255);
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "workspace".into()
    } else {
        slug.into()
    }
}

/// Return a stable conflict when a concurrent request takes the slug.
pub(crate) fn workspace_conflict(error: laravel::Error) -> laravel::Error {
    if global_tables::unique_violation(&error) {
        problem(
            StatusCode::CONFLICT,
            ErrorCode::Conflict,
            "A workspace with this slug already exists.",
        )
    } else {
        error
    }
}

/// List only the caller's memberships with forward/backward keyset traversal.
pub(crate) async fn index(
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<CursorPage<WorkspaceSummary>>> {
    principal.require_scope("workspace.read")?;
    let mut options = CursorQuery {
        cursor: None,
        limit: None,
    };
    for (name, value) in
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
    {
        match name.as_ref() {
            "cursor" => options.cursor = Some(value.into_owned()),
            "limit" => {
                options.limit = Some(value.parse().map_err(|_| {
                    InvalidInput::new().with("limit", "Enter an integer from 1 to 100.")
                })?)
            }
            _ => {}
        }
    }
    let limit = options.validated_limit()?;
    let (anchor, backward) = options
        .cursor
        .as_deref()
        .map(parse_cursor)
        .transpose()?
        .map_or((None, false), |(id, back)| (Some(id), back));
    let mut data = global_tables::list_workspaces(
        principal.id(),
        principal.token_workspace(),
        anchor,
        backward,
        limit + 1,
    )
    .await?;
    let more = data.len() > limit as usize;
    data.truncate(limit as usize);
    if backward {
        data.reverse();
    }
    let has_more = if backward {
        anchor.is_some() && !data.is_empty()
    } else {
        more
    };
    let has_previous = if backward { more } else { anchor.is_some() };
    let meta = CursorMeta {
        next_cursor: data
            .last()
            .filter(|_| has_more)
            .map(|row| cursor(&row.id, false)),
        prev_cursor: data
            .first()
            .filter(|_| has_previous)
            .map(|row| cursor(&row.id, true)),
        has_more,
    };
    Ok(Json(CursorPage { data, meta }))
}

fn cursor(id: &str, backward: bool) -> String {
    let direction = if backward { 'b' } else { 'f' };
    URL_SAFE_NO_PAD.encode(format!("{direction}:{id}"))
}

/// Decode only a known direction and a valid workspace ordering key.
fn parse_cursor(cursor: &str) -> laravel::Result<(Uuid, bool)> {
    let invalid = || InvalidInput::new().with("cursor", "The cursor is invalid.");
    let contents = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| invalid())?;
    let text = std::str::from_utf8(&contents).map_err(|_| invalid())?;
    let (direction, id) = text.split_once(':').ok_or_else(invalid)?;
    let backward = match direction {
        "b" => true,
        "f" => false,
        _ => return Err(invalid().into()),
    };
    Ok((Uuid::parse_str(id).map_err(|_| invalid())?, backward))
}
