//! Account projection, profile edits, and password and deletion commands.

use laravel::{
    auth::Auth,
    hash::Password,
    http::{Json, Request, StatusCode},
};
use serde::Deserialize;

use super::{
    auth,
    identity::{self, Me},
};
use crate::{
    http::auth::{Authentication, Identity, Principal},
    models::{
        accounts::{Account, User},
        global_tables,
    },
};

/// Read the authenticated human's profile and memberships.
pub(crate) async fn show(principal: Principal) -> laravel::Result<Json<Me>> {
    if !matches!(principal.identity(), Identity::Human(_)) {
        return Err(laravel::abort(403));
    }
    principal.require_scope("me.read")?;
    let account = global_tables::account(principal.id())
        .await?
        .ok_or_else(|| laravel::abort(401))?;
    let mut me = Me::for_account(account).await?;
    if let Some(workspace) = principal.token_workspace() {
        me.restrict_workspace(workspace);
    }
    Ok(Json(me))
}

/// Partial profile input. An omitted field retains its previous value.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileInput {
    #[serde(default, deserialize_with = "supplied")]
    name: Option<String>,
    #[serde(default, deserialize_with = "supplied")]
    email: Option<String>,
}

/// Explicit null is invalid for a supplied string field.
fn supplied<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

/// Apply partial edits and request a new verification link after an email change.
pub(crate) async fn patch_profile(
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<User>> {
    if principal.authentication() != &Authentication::Session {
        return Err(laravel::abort(403));
    }
    let input: ProfileInput = serde_json::from_value(request.json()?).map_err(|_| {
        laravel::validation::InvalidInput::new().with(
            "profile",
            "Supply only a name and email address as strings.",
        )
    })?;
    let name = input
        .name
        .as_deref()
        .map(|value| identity::name("name", value, 255))
        .transpose()?;
    let email = input
        .email
        .as_deref()
        .map(|value| identity::email(value, true))
        .transpose()?;
    let (account, changed) = global_tables::edit_account(principal.id(), name, email)
        .await
        .map_err(auth::account_email_error)?;
    if changed {
        auth::send_verification(&account).await?;
    }
    Ok(Json(account.into()))
}

/// Current and replacement passwords for a signed-in human.
#[derive(Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct PasswordInput {
    current_password: Password,
    password: Password,
    password_confirmation: Password,
}

/// Change the password and let the web guard rotate the current session.
pub(crate) async fn change_password(
    auth: Auth<Account>,
    Json(input): Json<PasswordInput>,
) -> laravel::Result<StatusCode> {
    auth::required_account(&auth).await?;
    auth::verify_password(&auth, "current_password", &input.current_password).await?;
    identity::new_password(&input.password, &input.password_confirmation)?;
    auth.update_password(&input.password).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Validate the active password before deleting the signed-in human.
pub(crate) async fn delete_profile(
    auth: Auth<Account>,
    Json(input): Json<auth::ConfirmInput>,
) -> laravel::Result<StatusCode> {
    let account = auth::required_account(&auth).await?;
    auth::verify_password(&auth, "password", &input.password).await?;
    global_tables::delete_account(&account.id)
        .await
        .map_err(|error| {
            if global_tables::foreign_key_violation(&error) {
                laravel::abort(409)
            } else {
                error
            }
        })?;
    auth.logout().await?;
    Ok(StatusCode::NO_CONTENT)
}
