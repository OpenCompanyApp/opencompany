//! Telegram tenant state. Global credential discovery is confined to the audited
//! installation table boundary. Every operation here binds a workspace.

use crate::models::workspace_scope::{Direct, ScopedModel, WorkspaceOwned};
use laravel::{
    model::{Column, model},
    str::Uuid,
};

mod conversations;
mod deliveries;
mod interactions;
pub(crate) use interactions::{
    close_approval, close_expired, expired_count, issue_approval, issue_link, link, linked,
    open_approval,
};
mod media;
mod operations;
pub(crate) use media::{claim_media, due_media, enrich_file, media_state, owns_media};
mod receipts;
mod subscriptions;
pub(crate) use operations::{Health, Profile, default_setting, profile, save_health};
pub(crate) use subscriptions::digest_subscriptions;

pub(crate) use conversations::{
    Conversation, Mapping, bind_conversation, conversation, conversation_for_destination,
    detach_invalid, has_split_alias, map_message, mapping_for_external, mapping_for_message,
    remember_conversation,
};
pub(crate) use deliveries::{
    Delivery, DeliveryDraft, claim_delivery, deliveries, delivery, delivery_state, due_deliveries,
    enqueue, failed_deliveries, has_delivery, has_reply_delivery,
};
pub(crate) use receipts::{
    accept, batch_for, due_receipts, failed_receipts, receipt, receipts, replay, retry_failure,
    set_receipt_state,
};

/// Private projection of an enabled integration row. The settings adapter owns
/// decryption and hands only Telegram configuration to the channel domain.
#[model(table = "integration_settings")]
pub(crate) struct Setting {
    pub id: String,
    pub workspace_id: Uuid,
    pub integration_id: String,
    pub config: String,
    pub enabled: bool,
    pub is_default: bool,
    pub account_alias: String,
}
impl ScopedModel for Setting {
    type Owner = Direct;
}
impl WorkspaceOwned for Setting {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Resolve the exact enabled Telegram setting in the authorized tenant.
pub(crate) async fn enabled_setting(
    scope: &crate::models::workspace_scope::WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<Setting>> {
    scope
        .query::<Setting>()
        .filter(
            Setting::id.eq(id) & Setting::integration_id.eq("telegram") & Setting::enabled.eq(true),
        )
        .first()
        .await
}

/// Lock the enabled bot configuration before editing encrypted fields. Other
/// provider settings are preserved by editing the locked row's JSON.
pub(crate) async fn lock_setting(
    scope: &crate::models::workspace_scope::WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<Setting>> {
    use crate::models::workspace_scope::WorkspaceScope;
    Ok(WorkspaceScope::lock::<Setting>(scope, id.to_owned())
        .await?
        .filter(|row| row.enabled && row.integration_id == "telegram"))
}

/// Persist only the encrypted integration payload in the active scope.
pub(crate) async fn save_setting(
    scope: &crate::models::workspace_scope::WorkspaceScope,
    id: &str,
    encrypted: String,
) -> laravel::Result<()> {
    use crate::models::workspace_scope::{ScopedChanges, WorkspaceScope};
    WorkspaceScope::update::<Setting>(
        scope,
        id.to_owned(),
        ScopedChanges::default().set(Setting::config, encrypted)?,
    )
    .await?;
    Ok(())
}

/// Serialize bot configuration commands without holding the workspace lock
/// while Telegram responds. Webhook receipts can continue committing.
pub(crate) async fn serialize_setup<
    T: Send,
    F: std::future::Future<Output = laravel::Result<T>> + Send,
>(
    scope: &crate::models::workspace_scope::WorkspaceScope,
    operation: impl FnOnce() -> F + Send,
) -> laravel::Result<T> {
    use crate::models::workspace_scope::WorkspaceScope;
    WorkspaceScope::transaction(|| {
        Box::pin(async move {
            WorkspaceScope::serialize_workspace(scope, "telegram-setup").await?;
            Box::pin(operation()).await
        })
    })
    .await
}
