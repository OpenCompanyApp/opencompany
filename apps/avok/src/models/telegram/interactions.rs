//! Single-use Telegram interactions. Signed link capabilities are scoped
//! before storage is read and consumed alongside the identity write.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use serde_json::Value;

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

/// Telegram identity link or interactive card action.
#[model(table = "telegram_interactions")]
pub(crate) struct Interaction {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub integration_setting_id: String,
    pub token: String,
    pub interaction_type: String,
    pub target_id: Option<Uuid>,
    pub payload: Option<Value>,
    pub expires_at: Option<Timestamp>,
    pub resolved_at: Option<Timestamp>,
    pub resolved_by_id: Option<String>,
    pub final_status: Option<String>,
}
impl ScopedModel for Interaction {
    type Owner = Direct;
}
impl WorkspaceOwned for Interaction {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Issue a new capability with the verified external subject bound in storage.
pub(crate) async fn issue_link(
    scope: &WorkspaceScope,
    connection: &str,
    external_id: &str,
    username: Option<&str>,
    expires: Timestamp,
) -> laravel::Result<Interaction> {
    WorkspaceScope::create::<Interaction>(
        scope,
        Uuid::new_v4(),
        (),
        ScopedChanges::default()
            .set(Interaction::integration_setting_id, connection)?
            .set(Interaction::token, Uuid::new_v4().simple().to_string())?
            .set(Interaction::interaction_type, "identity_link")?
            .set(
                Interaction::payload,
                Some(
                    serde_json::json!({"telegram_user_id": external_id, "display_name": username}),
                ),
            )?
            .set(Interaction::expires_at, Some(expires))?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Missing inserted Telegram link."))
}

/// Load a link inside the workspace already authorized for the human.
pub(crate) async fn link(
    scope: &WorkspaceScope,
    token: &str,
) -> laravel::Result<Option<Interaction>> {
    scope
        .query::<Interaction>()
        .filter(Interaction::token.eq(token) & Interaction::interaction_type.eq("identity_link"))
        .first()
        .await
}

/// Finalize a claim under the workspace lock.
pub(crate) async fn linked(scope: &WorkspaceScope, link: Uuid, user: &str) -> laravel::Result<()> {
    WorkspaceScope::update::<Interaction>(
        scope,
        link,
        ScopedChanges::default()
            .set(Interaction::resolved_at, Some(Timestamp::now()))?
            .set(Interaction::resolved_by_id, Some(user.to_owned()))?
            .set(Interaction::final_status, Some("linked".to_owned()))?,
    )
    .await?;
    Ok(())
}

/// Number of expired unresolved interactions for the selected bot.
pub(crate) async fn expired_count(scope: &WorkspaceScope, setting: &str) -> laravel::Result<u64> {
    expired(scope, setting).count().await
}

fn expired(
    scope: &WorkspaceScope,
    setting: &str,
) -> crate::models::workspace_scope::ScopedQuery<Interaction> {
    scope
        .query::<Interaction>()
        .filter(
            Interaction::integration_setting_id.eq(setting) & Interaction::resolved_at.is_null(),
        )
        .filter(Interaction::expires_at.le(Some(Timestamp::now())))
}

/// Close a bounded set of expired interaction tokens without invoking Bot API
/// or touching already resolved approval decisions.
pub(crate) async fn close_expired(scope: &WorkspaceScope, setting: &str) -> laravel::Result<()> {
    let now = Timestamp::now();
    for row in expired(scope, setting).limit(200).get().await? {
        WorkspaceScope::update::<Interaction>(
            scope,
            row.id,
            ScopedChanges::default()
                .set(Interaction::resolved_at, Some(now))?
                .set(Interaction::final_status, Some("expired".to_owned()))?,
        )
        .await?;
    }
    Ok(())
}

/// Issue an opaque single-use button bound to the exact recipient and lane.
pub(crate) async fn issue_approval(
    scope: &WorkspaceScope,
    setting: &str,
    approval: Uuid,
    payload: Value,
    expires: Timestamp,
) -> laravel::Result<String> {
    let token = Uuid::new_v4().simple().to_string();
    WorkspaceScope::create::<Interaction>(
        scope,
        Uuid::new_v4(),
        (),
        ScopedChanges::default()
            .set(Interaction::integration_setting_id, setting)?
            .set(Interaction::token, &token)?
            .set(Interaction::interaction_type, "approval")?
            .set(Interaction::target_id, Some(approval))?
            .set(Interaction::payload, Some(payload))?
            .set(Interaction::expires_at, Some(expires))?,
    )
    .await?;
    Ok(token)
}

/// Load only an unused, unexpired button within the authenticated connection.
pub(crate) async fn open_approval(
    scope: &WorkspaceScope,
    setting: &str,
    token: &str,
) -> laravel::Result<Option<Interaction>> {
    scope
        .query::<Interaction>()
        .filter(
            Interaction::integration_setting_id.eq(setting)
                & Interaction::interaction_type.eq("approval"),
        )
        .filter(Interaction::token.eq(token) & Interaction::resolved_at.is_null())
        .filter(Interaction::expires_at.gt(Some(Timestamp::now())))
        .first()
        .await
}

/// Close a button after Work consumes its decision in the same commit.
pub(crate) async fn close_approval(
    scope: &WorkspaceScope,
    id: Uuid,
    actor: &str,
    status: &str,
) -> laravel::Result<()> {
    WorkspaceScope::update::<Interaction>(
        scope,
        id,
        ScopedChanges::default()
            .set(Interaction::resolved_at, Some(Timestamp::now()))?
            .set(Interaction::resolved_by_id, Some(actor.to_owned()))?
            .set(Interaction::final_status, Some(status.to_owned()))?,
    )
    .await?;
    Ok(())
}
