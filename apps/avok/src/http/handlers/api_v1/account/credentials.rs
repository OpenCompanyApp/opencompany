//! Browser-only management for framework sessions and workspace personal tokens.

use std::time::Duration;

use laravel::{
    auth::Auth,
    config::session::Driver,
    http::{IntoResponse, Json, Request, Response, StatusCode},
    routing::Params,
    session::Session,
    str::Uuid,
    validation::InvalidInput,
};
use serde::Deserialize;

use crate::{
    domains::account::{credentials::issue_personal, valid_id},
    http::{
        api_v1::{CursorPage, ErrorCode, problem},
        auth::{
            Authentication, AuthorizedWorkspace, Identity, Principal,
            tokens::{TokenMetadata, Tokens},
        },
    },
    models::{
        account::sessions::{self, SessionDevice},
        accounts::Account,
        tables_lists_page::{Page, PageRequest, page_directory},
    },
};

use super::{Query, meta};

/// Reject bearer calls and use the exact idle window of the active session store.
fn database_lifetime(principal: &Principal) -> laravel::Result<i64> {
    if principal.authentication() != &Authentication::Session
        || !matches!(principal.identity(), Identity::Human(_))
    {
        return Err(laravel::abort(403));
    }
    let settings = &laravel::config().session;
    if settings.driver != Driver::Database || settings.connection.is_some() {
        return Err(problem(
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::ServiceUnavailable,
            "Session management requires the default database session store.",
        ));
    }
    Ok(i64::try_from(Duration::from(settings.lifetime).as_secs())?)
}

fn valid_selector(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Page the current human's live devices without returning session credentials.
pub(crate) async fn devices(
    principal: Principal,
    session: Session,
    request: Request,
) -> laravel::Result<Json<CursorPage<SessionDevice>>> {
    let lifetime = database_lifetime(&principal)?;
    let query = Query::from_request(&request)?;
    let page = PageRequest::<String, String>::parse(query.limit, query.cursor.as_deref())?
        .validate_keys(|key, id| valid_selector(id) && key == Some(id))?;
    let rows = sessions::active_account_sessions(principal.id(), &session.id(), lifetime).await?;
    let Page {
        data,
        next,
        previous,
    } = page_directory(rows, page, |row| (row.id.clone(), row.id.clone()))?;
    Ok(Json(CursorPage {
        data,
        meta: meta(next, previous),
    }))
}

/// Identify the owned device by its public selector.
#[derive(Deserialize)]
pub(crate) struct DevicePath {
    session: String,
}

/// Revoke a live device. Revoking the current device also rotates its cookies.
pub(crate) async fn revoke_device(
    principal: Principal,
    auth: Auth<Account>,
    session: Session,
    Params(path): Params<DevicePath>,
) -> laravel::Result<StatusCode> {
    let lifetime = database_lifetime(&principal)?;
    if !valid_selector(&path.session) {
        return Err(laravel::abort(404));
    }
    let current =
        sessions::revoke_account_session(principal.id(), &path.session, &session.id(), lifetime)
            .await?
            .ok_or_else(|| laravel::abort(404))?;
    if current {
        auth.logout().await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// List metadata for personal credentials in the selected workspace.
pub(crate) async fn tokens(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<CursorPage<TokenMetadata>>> {
    let query = Query::from_request(&request)?;
    let page = PageRequest::<String, String>::parse(query.limit, query.cursor.as_deref())?
        .validate_keys(|key, id| Uuid::parse_str(id).is_ok() && key == Some(id))?;
    let rows = Tokens::list_personal(&principal, &workspace).await?;
    let Page {
        data,
        next,
        previous,
    } = page_directory(rows, page, |row| {
        let id = row.id.to_string();
        (id.clone(), id)
    })?;
    Ok(Json(CursorPage {
        data,
        meta: meta(next, previous),
    }))
}

/// Inputs that restrict the credential's effective workspace rights and lifetime.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenInput {
    name: String,
    scopes: Vec<String>,
    expires_in_seconds: i64,
}

/// Issue a personal token through the identity service. The secret appears only
/// in this non-cacheable response. The list and revoke endpoints use metadata.
pub(crate) async fn issue_token(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Response> {
    let input: TokenInput = serde_json::from_value(request.json()?).map_err(|_| {
        InvalidInput::new().with("token", "Supply the token name, scopes and lifetime.")
    })?;
    let name = input.name.trim();
    let mut invalid = InvalidInput::new();
    if !valid_id(name) {
        invalid.add("name", "Enter a token name of 1 to 255 characters.");
    }
    if !(1..=31_536_000).contains(&input.expires_in_seconds) {
        invalid.add(
            "expires_in_seconds",
            "Enter a lifetime between 1 second and 365 days.",
        );
    }
    let unique = input
        .scopes
        .iter()
        .collect::<std::collections::BTreeSet<_>>();
    if !(1..=32).contains(&input.scopes.len())
        || unique.len() != input.scopes.len()
        || input.scopes.iter().any(String::is_empty)
    {
        invalid.add("scopes", "Supply between 1 and 32 distinct scopes.");
    }
    if !invalid.is_empty() {
        return Err(invalid.into());
    }
    if principal.authentication() != &Authentication::Session {
        return Err(laravel::abort(403));
    }
    let key = request
        .header("idempotency-key")
        .filter(|key| {
            (1..=128).contains(&key.len())
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._~-".contains(&byte))
        })
        .ok_or_else(|| {
            InvalidInput::new().with(
                "idempotency_key",
                "A valid Idempotency-Key header is required.",
            )
        })?;
    let token = issue_personal(
        &principal,
        &workspace,
        key,
        name,
        &input.scopes,
        input.expires_in_seconds,
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        [("cache-control", "no-store")],
        Json(serde_json::json!({"token": token.metadata, "secret": token.secret })),
    )
        .into_response())
}

/// Path identifier of one personal access token.
#[derive(Deserialize)]
pub(crate) struct TokenPath {
    workspace: String,
    token: String,
}

/// Revoke only a credential belonging to this human and workspace.
pub(crate) async fn revoke_token(
    principal: Principal,
    Params(path): Params<TokenPath>,
) -> laravel::Result<StatusCode> {
    let workspace_id = Uuid::parse_str(&path.workspace).map_err(|_| laravel::abort(404))?;
    let workspace = AuthorizedWorkspace::read(&principal, workspace_id).await?;
    let id = Uuid::parse_str(&path.token).map_err(|_| laravel::abort(404))?;
    if !Tokens::revoke_personal(&principal, &workspace, id).await? {
        return Err(laravel::abort(404));
    }
    Ok(StatusCode::NO_CONTENT)
}
