//! Stateless Mini App authentication with Telegram initData. Signed launch
//! fields are never accepted as workspace roles or application credentials.

use std::{collections::BTreeMap, time::Duration};

use laravel::{http::StatusCode, str::Uuid, time::Timestamp};
use opencompany_channels::telegram::mini_app::verify_hmac;
use serde_json::Value;

use crate::{
    http::{
        api_v1::{ErrorCode, problem},
        auth::AuthorizedWorkspace,
    },
    models::global_tables,
};

use super::settings::{ChatAdapterSettings, Connection, StoredSettings, TelegramSettings};

/// One permitted workspace selected from the current launch and membership.
pub(crate) struct Session {
    pub workspace: AuthorizedWorkspace,
    pub connection: Connection,
    pub human: String,
    pub external: String,
    pub verified: Value,
}

/// Verify the launch independently of cookies or a requested tenant. An
/// installation can use the same bot for more than one tenant, but only each
/// tenant's default connection is eligible for Mini App access.
pub(crate) async fn sessions(
    settings: &TelegramSettings,
    init_data: &str,
) -> laravel::Result<BTreeMap<Uuid, Session>> {
    if !settings.mini_app {
        return Err(problem(
            StatusCode::NOT_FOUND,
            ErrorCode::AuthorizationReason("telegram_mini_app_disabled".into()),
            "The Telegram Mini App is disabled.",
        ));
    }
    let now = Timestamp::now().as_second();
    let mut defaults = BTreeMap::new();
    for row in StoredSettings
        .candidates()
        .await?
        .into_iter()
        .filter(|row| row.default_account)
    {
        defaults.entry(row.workspace).or_insert(row);
    }
    let mut verified = Vec::new();
    for (id, connection) in defaults {
        if let Ok(fields) = verify_hmac(
            init_data,
            &connection.config.api_key,
            now,
            Duration::from_secs(86_400),
        ) && let Some(external) = fields["user"]["id"].as_u64().filter(|id| *id != 0)
        {
            verified.push((id, connection, fields, external.to_string()));
        }
    }
    let Some((_, _, _, external)) = verified.first() else {
        return Err(problem(
            StatusCode::UNAUTHORIZED,
            ErrorCode::AuthorizationReason("invalid_init_data".into()),
            "Open the Mini App from Telegram to refresh your signed launch data.",
        ));
    };
    let human = global_tables::telegram_identity(external)
        .await?
        .ok_or_else(unlinked)?;
    let mut result = BTreeMap::new();
    for (id, connection, verified, external) in verified {
        if !connection.config.permits(&external) {
            continue;
        }
        let workspace = match AuthorizedWorkspace::read_for_human(&human, id).await {
            Ok(workspace) => workspace,
            Err(error) if matches!(error.status().as_u16(), 403 | 404) => continue,
            Err(error) => return Err(error),
        };
        result.insert(
            id,
            Session {
                workspace,
                connection,
                human: human.clone(),
                external,
                verified,
            },
        );
    }
    Ok(result)
}

/// Missing identity and missing discovery membership have the same treatment.
pub(crate) fn unlinked() -> laravel::Error {
    problem(
        StatusCode::FORBIDDEN,
        ErrorCode::AuthorizationReason("telegram_user_not_linked".into()),
        "Link your OpenCompany account with /link in Telegram.",
    )
}

/// Resolve a Work preview using only the verified Mini App identity.
pub(crate) async fn approvals(session: &Session, target: Option<&str>) -> laravel::Result<Value> {
    super::approval_panel::panel(session, target).await
}

/// Read a document preview through the signed actor's Docs policy.
pub(crate) async fn documents(session: &Session, target: Option<&str>) -> laravel::Result<Value> {
    super::docs_panel::panel(session, target).await
}

/// Keep canonical slug hyphens in SPA bookmarks while escaping path delimiters.
pub(super) fn workspace_url(base_path: &str, slug: &str, page: &str) -> String {
    const SLUG_ENCODE_SET: &percent_encoding::AsciiSet =
        &percent_encoding::NON_ALPHANUMERIC.remove(b'-');
    let slug = percent_encoding::utf8_percent_encode(slug, SLUG_ENCODE_SET);
    format!("{}/w/{slug}/{page}", base_path.trim_end_matches('/'))
}
