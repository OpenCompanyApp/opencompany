//! Exercise workspace ownership on each storage projection used by administration.

use app::models::{
    workspace_admin::{
        grants::{Agent, PolicyGrant},
        ledger::AuditEntry,
        membership::{Invitation, Member, Profile},
        operations::{Chunk, EmbeddingCache, McpHealth, Routine, RunHealth, Summary},
        settings::Setting,
    },
    workspace_scope::{ScopedModel, WorkspaceScope},
};
use laravel::{str::Uuid, testing::prelude::Application};

#[path = "support/identity.rs"]
mod identity;

/// Both scopes run the same lookup against a real key. Foreign reads and deletes
/// must behave exactly like a missing key, while the owning row remains intact.
async fn isolated<M: ScopedModel>(owns: &WorkspaceScope, foreign: &WorkspaceScope, id: M::Key) {
    assert!(owns.find::<M>(id.clone()).await.unwrap().is_some());
    assert!(foreign.find::<M>(id.clone()).await.unwrap().is_none());
    assert_eq!(foreign.delete::<M>(id.clone()).await.unwrap(), 0);
    assert!(owns.find::<M>(id).await.unwrap().is_some());
}

#[laravel::test]
async fn administrative_storage_projects_rows_only_under_their_tenant(_app: Application) {
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let owner = WorkspaceScope::new(a);
    let foreign = WorkspaceScope::new(b);
    identity::actor_in_workspace("owner", a, "admin")
        .await
        .unwrap();
    identity::actor_in_workspace("other", b, "member")
        .await
        .unwrap();
    let member = laravel::db::query!("SELECT id FROM workspace_members WHERE workspace_id = {a}")
        .scalar::<Uuid>()
        .await
        .unwrap()
        .unwrap();
    let invitation = Uuid::new_v4();
    let grant = Uuid::new_v4();
    let chunk = Uuid::new_v4();
    let summary = Uuid::new_v4();
    let task = Uuid::new_v4();
    let run = Uuid::new_v4();
    let audit = "00000000000000000000000001";

    laravel::db::query!(
        "INSERT INTO users (id,name,type,workspace_id) VALUES ('agent','Agent','agent',{a})"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!("INSERT INTO workspace_invitations
        (id,workspace_id,email,role,token,inviter_id,created_at,updated_at)
        VALUES ({invitation},{a},'invite@example.test','member','fixture-token','owner',now(),now())")
        .statement().await.unwrap();
    laravel::db::query!(
        "INSERT INTO policy_grants (id,workspace_id,agent_id,tool_slug,scope,created_at)
        VALUES ({grant},{a},'agent','test_tool','always',now())"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO app_settings (id,workspace_id,key,category,value)
        VALUES ('setting',{a},'org_name','organization','\"Example\"'::json)"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!("INSERT INTO authorization_ledger_entries (id,workspace_id,sequence,kind,action,effect,
        reason_code,actor_type,policy_version,policy_hash,occurred_at,entry_hash)
        VALUES ({audit},{a},1,'decision','workspace.write','allow','membership','human','fixture','fixture',now(),'fixture')")
        .statement().await.unwrap();
    laravel::db::query!(
        "INSERT INTO channels (id, workspace_id, name) VALUES ('channel',{a},'Channel')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO conversation_summaries (id,workspace_id,channel_id,agent_id,summary)
        VALUES ({summary},{a},'channel','agent','Summary')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO documents (id, workspace_id, title,content,author_id)
        VALUES ('document',{a},'Document','Contents','owner')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO document_chunks (id,workspace_id,document_id,content,content_hash,embedding)
        VALUES ({chunk},{a},'document','Chunk','hash','[1,2,3]'::vector)"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO embedding_cache (id,workspace_id,provider,model,embedding)
        VALUES ('cache',{a},'fixture','fixture','[1,2,3]'::vector)"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO routines (id,workspace_id,name,cron_expression)
        VALUES ('routine',{a},'Routine','* * * * *')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO mcp_servers (id,workspace_id,name,slug,url)
        VALUES ('server',{a},'Server','server','https://mcp.example.test')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO tasks (id,workspace_id,title,requester_id) VALUES ({task},{a},'Task','owner')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!("INSERT INTO agent_runs (id,workspace_id,task_id,kind) VALUES ({run},{a},{task},'assigned_task')")
        .statement().await.unwrap();

    isolated::<Profile>(&owner, &foreign, a).await;
    isolated::<Member>(&owner, &foreign, member).await;
    isolated::<Invitation>(&owner, &foreign, invitation).await;
    isolated::<Agent>(&owner, &foreign, "agent".into()).await;
    isolated::<PolicyGrant>(&owner, &foreign, grant).await;
    isolated::<Setting>(&owner, &foreign, "setting".into()).await;
    isolated::<AuditEntry>(&owner, &foreign, audit.into()).await;
    isolated::<Summary>(&owner, &foreign, summary).await;
    isolated::<Chunk>(&owner, &foreign, chunk).await;
    isolated::<EmbeddingCache>(&owner, &foreign, "cache".into()).await;
    isolated::<Routine>(&owner, &foreign, "routine".into()).await;
    isolated::<McpHealth>(&owner, &foreign, "server".into()).await;
    isolated::<RunHealth>(&owner, &foreign, run).await;
}
