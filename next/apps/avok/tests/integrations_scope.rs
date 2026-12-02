//! Every legacy or new integration row resolves only within its workspace.

use app::models::{
    api_replays::RequestReceipt,
    integrations::{
        codex::DeviceAttempt,
        gateway::GatewayKey,
        mcp::McpServer,
        settings::ProviderSettings,
        telegram::{Conversation, Delivery, Interaction, Profile, Receipt},
    },
    workspace_admin::{
        operations::{Chunk, EmbeddingCache},
        settings::Setting,
    },
    workspace_scope::{ScopedChanges, WorkspaceScope},
};
use laravel::{str::Uuid, testing::prelude::*};

#[path = "support/identity.rs"]
mod identity;

#[laravel::test]
async fn integration_models_reject_known_foreign_ids(_app: Application) {
    // Fixture SQL deliberately bypasses the repository so the test can present
    // real known record IDs directly to both tenant capabilities.
    let foreign = Uuid::new_v4();
    let local = Uuid::new_v4();
    let actor = "scope-operator";
    identity::actor_in_workspace(actor, foreign, "admin")
        .await
        .unwrap();
    identity::actor_in_workspace(actor, local, "admin")
        .await
        .unwrap();

    let setting = Uuid::new_v4().to_string();
    let server = Uuid::new_v4().to_string();
    let replay = "known-replay";
    let receipt_body = serde_json::json!("encrypted").to_string();
    let key = Uuid::new_v4();
    let attempt = Uuid::new_v4();
    let memory = "known-memory";
    let chunk = Uuid::new_v4();
    let document = "scope-document";
    let cache = "scope-cache";
    let profile = Uuid::new_v4();
    let receipt = Uuid::new_v4();
    let delivery = Uuid::new_v4();
    let conversation = Uuid::new_v4();
    let interaction = Uuid::new_v4();

    laravel::db::query!(
        "INSERT INTO integration_settings (id, workspace_id, integration_id, config)
        VALUES ({setting}, {foreign}, 'telegram', 'encrypted')"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO mcp_servers (id, workspace_id, name, slug, url)
        VALUES ({server}, {foreign}, 'MCP', 'mcp', 'encrypted')"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO api_request_replays (id, workspace_id, payload_hash, status, body, expires_at)
        VALUES ({replay}, {foreign}, 'hash', 201, {receipt_body}::json, now())"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO ai_gateway_api_keys (id, workspace_id, name, key_hash, key_prefix)
        VALUES ({key}, {foreign}, 'Gateway', 'hash', 'prefix')"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!("INSERT INTO codex_device_attempts (id, workspace_id, issuer_id, challenge, expires_at, next_poll_at)
        VALUES ({attempt}, {foreign}, {actor}, 'encrypted', now(), now())").insert().await.unwrap();
    laravel::db::query!(
        "INSERT INTO app_settings (id, workspace_id, category, key, value)
        VALUES ({memory}, {foreign}, 'memory', 'memory_compaction_enabled', 'true'::json)"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO documents (id, workspace_id, title, content, author_id)
        VALUES ({document}, {foreign}, 'Document', 'content', {actor})"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!("INSERT INTO document_chunks (id, workspace_id, document_id, content, content_hash, embedding)
        VALUES ({chunk}, {foreign}, {document}, 'content', 'hash', '[1,2]'::vector)").insert().await.unwrap();
    laravel::db::query!(
        "INSERT INTO embedding_cache (id, workspace_id, provider, model, embedding)
        VALUES ({cache}, {foreign}, 'provider', 'model', '[1,2]'::vector)"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO telegram_integration_profiles (id, workspace_id, integration_setting_id)
        VALUES ({profile}, {foreign}, {setting})"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO telegram_update_receipts
        (id, workspace_id, integration_setting_id, update_id, payload_hash, payload, received_at)
        VALUES ({receipt}, {foreign}, {setting}, '1', 'hash', '[]'::json, now())"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO telegram_deliveries (id, workspace_id, integration_setting_id, chat_id)
        VALUES ({delivery}, {foreign}, {setting}, '1')"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO telegram_conversations (id, workspace_id, integration_setting_id, chat_id)
        VALUES ({conversation}, {foreign}, {setting}, '1')"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!("INSERT INTO telegram_interactions (id, workspace_id, integration_setting_id, token, interaction_type)
        VALUES ({interaction}, {foreign}, {setting}, 'proof', 'test')").insert().await.unwrap();

    let scope = WorkspaceScope::new(local);
    let owner = WorkspaceScope::new(foreign);
    macro_rules! deny {
        ($model:ty, $key:expr) => {
            let key = $key;
            assert!(owner.find::<$model>(key.clone()).await.unwrap().is_some());
            assert!(scope.find::<$model>(key.clone()).await.unwrap().is_none());
            assert_eq!(
                WorkspaceScope::delete::<$model>(&scope, key).await.unwrap(),
                0
            );
        };
        ($model:ty, $key:expr, $column:expr, $value:expr) => {
            let key = $key;
            assert_eq!(
                WorkspaceScope::update::<$model>(
                    &scope,
                    key.clone(),
                    ScopedChanges::default().set($column, $value).unwrap(),
                )
                .await
                .unwrap(),
                0
            );
            deny!($model, key);
        };
    }
    deny!(ProviderSettings, setting, ProviderSettings::enabled, false);
    deny!(McpServer, server, McpServer::name, "forged");
    deny!(RequestReceipt, replay.to_string());
    deny!(GatewayKey, key, GatewayKey::name, "forged");
    deny!(DeviceAttempt, attempt, DeviceAttempt::challenge, "forged");
    deny!(Setting, memory.to_string());
    deny!(Chunk, chunk);
    deny!(EmbeddingCache, cache.to_string());
    deny!(Profile, profile, Profile::health_status, "forged");
    deny!(Receipt, receipt);
    deny!(Delivery, delivery);
    deny!(Conversation, conversation);
    deny!(Interaction, interaction);
}
