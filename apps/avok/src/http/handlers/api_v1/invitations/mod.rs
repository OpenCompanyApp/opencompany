//! Public invitation lookup and single-use acceptance.

use laravel::{
    auth::Auth,
    hash::Password,
    http::{Json, Request},
    routing::Params,
};
use serde::Deserialize;

use super::identity::{self, Me, WorkspaceEntry};
use crate::models::{
    accounts::Account,
    global_tables::{self, Invitation, Recipient},
};

/// Guest credentials for an invite. The signed invitation supplies the email.
#[derive(Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct GuestInput {
    name: String,
    password: Password,
    password_confirmation: Password,
}

/// Return one active invitation as resolved by its opaque token.
pub(crate) async fn show(Params(token): Params<String>) -> laravel::Result<Json<Invitation>> {
    let invite = global_tables::active_invitation(&token, false)
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    Ok(Json(invite))
}

/// Sign in a verified guest or retain the existing invitee's session.
pub(crate) async fn accept(
    Params(token): Params<String>,
    auth: Auth<Account>,
    request: Request,
) -> laravel::Result<Json<WorkspaceEntry>> {
    // Invalid/stale invitations return 404 even when a guest omits the body.
    global_tables::active_invitation(&token, false)
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    let current = auth.user().await?;
    let (account, workspace) = if let Some(current) = &current {
        global_tables::accept_invitation(&token, Recipient::Member(&current.id)).await?
    } else {
        let input: GuestInput = request.json()?;
        let name = identity::name("name", &input.name, 255)?;
        identity::new_password(&input.password, &input.password_confirmation)?;
        let hash = laravel::hash::make(&input.password).await?;
        global_tables::accept_invitation(
            &token,
            Recipient::Guest {
                name,
                hash: hash.as_str(),
            },
        )
        .await?
    };
    if current.is_none() {
        auth.login(&account).await?;
    }
    Ok(Json(WorkspaceEntry {
        me: Me::for_account(account).await?,
        workspace,
    }))
}
