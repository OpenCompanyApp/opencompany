//! Installation bootstrap and its public setup-required flag.

use laravel::{
    auth::Auth,
    hash::Password,
    http::{Json, Request, StatusCode},
};
use serde::{Deserialize, Serialize};

use super::{
    auth,
    identity::{self, Me, WorkspaceEntry},
    workspaces,
};
use crate::{
    http::api_v1::{ErrorCode, problem},
    models::{
        accounts::Account,
        global_tables::{self, NewWorkspace},
    },
};

/// Whether the installation still needs its first account.
#[derive(Serialize)]
pub(crate) struct SetupStatus {
    required: bool,
}

/// Account and workspace inputs for atomic first-run setup.
#[derive(Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetupInput {
    name: String,
    email: String,
    password: Password,
    password_confirmation: Password,
    workspace_name: String,
}

/// Public first-run status. Only a human account closes setup.
pub(crate) async fn show() -> laravel::Result<Json<SetupStatus>> {
    Ok(Json(SetupStatus {
        required: global_tables::account_flags().await?.0,
    }))
}

/// Create and sign in the first human and provision their initial workspace.
pub(crate) async fn store(
    auth: Auth<Account>,
    request: Request,
) -> laravel::Result<(StatusCode, Json<WorkspaceEntry>)> {
    if !global_tables::account_flags().await?.0 || auth.user().await?.is_some() {
        return Err(setup_complete());
    }
    let input: SetupInput = request.json()?;
    let name = identity::name("name", &input.name, 255)?;
    let email = identity::email(&input.email, true)?;
    identity::new_password(&input.password, &input.password_confirmation)?;
    let workspace_name = identity::name("workspace_name", &input.workspace_name, 255)?;
    let slug = workspaces::slugify(workspace_name);
    let hash = laravel::hash::make(&input.password).await?;
    let (account, workspace) = global_tables::bootstrap(
        name,
        email,
        hash.as_str(),
        NewWorkspace {
            name: workspace_name,
            slug: &slug,
            icon: "ph:buildings",
            color: "neutral",
        },
    )
    .await
    .map_err(workspaces::workspace_conflict)?
    .ok_or_else(setup_complete)?;

    auth::send_verification(&account).await?;
    auth.login(&account).await?;
    Ok((
        StatusCode::CREATED,
        Json(WorkspaceEntry {
            me: Me::for_account(account).await?,
            workspace,
        }),
    ))
}

fn setup_complete() -> laravel::Error {
    problem(
        StatusCode::FORBIDDEN,
        ErrorCode::SetupComplete,
        "Setup has already been completed.",
    )
}
