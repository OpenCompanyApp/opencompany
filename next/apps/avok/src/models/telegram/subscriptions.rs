//! Existing Telegram subscriptions for the built-in digest routine.

use laravel::{
    model::{Column, model},
    str::Uuid,
};
use serde_json::Value;

use crate::models::workspace_scope::{Direct, ScopedModel, WorkspaceOwned, WorkspaceScope};

/// The optional local delivery time lives in filters, alongside any legacy
/// preferences that Avok does not need to modify.
#[model(table = "telegram_subscriptions")]
pub(crate) struct Subscription {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub integration_setting_id: String,
    pub scope_type: String,
    pub scope_id: String,
    pub event_type: String,
    pub filters: Option<Value>,
    pub schedule: Option<String>,
    pub timezone: String,
    pub enabled: bool,
}
impl ScopedModel for Subscription {
    type Owner = Direct;
}
impl WorkspaceOwned for Subscription {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Enumerate enabled digest subscriptions in the caller's workspace only.
pub(crate) async fn digest_subscriptions(
    scope: &WorkspaceScope,
) -> laravel::Result<Vec<Subscription>> {
    scope
        .query::<Subscription>()
        .filter(
            Subscription::scope_type.eq("telegram_conversation")
                & Subscription::event_type.eq("workspace_digest"),
        )
        .filter(Subscription::enabled.eq(true))
        .order_by(Subscription::id.asc())
        .get()
        .await
}
