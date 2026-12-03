//! Versioned directory views and the signed-in member's presence endpoint.

use laravel::{
    container::Inject,
    http::{Json, NoContent},
    routing::Params,
};
use serde::Deserialize;

use super::directory_page::{PageQuery, page};
use crate::{
    domains::{
        chat::{not_found, valid_id},
        events::Gateway,
        people,
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
    },
    models::people::{self as directory, Person},
};

#[derive(Deserialize)]
pub(crate) struct PersonPath {
    person: String,
}

#[derive(Deserialize)]
pub(crate) struct PresenceInput {
    presence: String,
}

/// List human members in the path tenant with a bounded cursor.
pub(crate) async fn list(
    workspace: AuthorizedWorkspace,
    axum::extract::Query(query): axum::extract::Query<PageQuery>,
) -> laravel::Result<Json<CursorPage<Person>>> {
    let (limit, cursor) = query.validate()?;
    let rows = directory::page(workspace.scope(), cursor.as_ref(), limit + 1).await?;
    Ok(Json(page(rows, cursor.as_ref(), limit, |row| {
        (&row.name, &row.id)
    })?))
}

/// Resolve the requested person only through their tenant membership.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    Params(path): Params<PersonPath>,
) -> laravel::Result<Json<Person>> {
    if !valid_id(&path.person) {
        return Err(not_found());
    }
    Ok(Json(
        directory::person(workspace.scope(), &path.person)
            .await?
            .ok_or_else(not_found)?,
    ))
}

/// Refresh only the authenticated caller's status.
pub(crate) async fn presence(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    gateway: Inject<Gateway>,
    body: Result<axum::Json<PresenceInput>, axum::extract::rejection::JsonRejection>,
) -> laravel::Result<NoContent> {
    let axum::Json(body) =
        body.map_err(|_| crate::domains::chat::invalid("presence", "Supply a presence status."))?;
    people::heartbeat(&gateway, &workspace, &principal, &body.presence).await?;
    Ok(NoContent)
}
