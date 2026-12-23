//! Real PostgreSQL commits exercise the event log's serialization boundary.

mod support;

use app::{
    domains::events::{Actor, ActorType, Causality, EventAudience, EventEnvelope, EventLog},
    models::workspace_scope::{WorkspaceScope, listener::Listener},
};
use std::time::Duration;
use support::ScratchDatabase;
use uuid::Uuid;

fn event(key: &str) -> EventEnvelope {
    let mut event = EventEnvelope::new(
        "task.updated".parse().unwrap(),
        "tasks".parse().unwrap(),
        Actor {
            kind: ActorType::System,
            id: None,
        },
        EventAudience::Workspace,
    );
    event.idempotency_key = Some(key.into());
    event
}

#[tokio::test]
async fn append_serializes_commits_and_only_notifies_committed_events() {
    ScratchDatabase::run(|scratch| async move {
        let migration = scratch.migrate();
        assert!(
            migration.status.success(),
            "{}",
            String::from_utf8_lossy(&migration.stderr)
        );
        let connection = &scratch.connection;
        let workspace = Uuid::new_v4();
        let other = Uuid::new_v4();
        connection
            .query("INSERT INTO workspaces (id, name, slug) VALUES ($1,'A','a'),($2,'B','b')")
            .bind(workspace)
            .bind(other)
            .statement()
            .await
            .unwrap();
        let (scope, foreign) = (WorkspaceScope::new(workspace), WorkspaceScope::new(other));
        let database = scratch.url().parse().unwrap();
        let mut listener = Listener::connect(&database, "oc_workspace_event")
            .await
            .unwrap();
        let log = EventLog::default();
        let mut first = connection.begin().await.unwrap();
        let mut original = event("once");
        original.payload = Some(serde_json::json!({"x": 1}));
        let a = log.append(&scope, original, &mut first).await.unwrap();

        // A second transaction can start before the first commits, but it cannot
        // advance the same workspace's committed fence. Another workspace can.
        let mut independent = connection.begin().await.unwrap();
        let b = log
            .append(&foreign, event("once"), &mut independent)
            .await
            .unwrap();
        assert_ne!(a.cursor.namespace(), b.cursor.namespace());
        assert_eq!(a.cursor.position(), 1);
        assert_eq!(b.cursor.position(), 1);
        independent.rollback().await.unwrap();
        let mut second = connection.begin().await.unwrap();
        let c = {
            let pending = log.append(&scope, event("next"), &mut second);
            tokio::pin!(pending);
            assert!(
                tokio::time::timeout(Duration::from_millis(75), &mut pending)
                    .await
                    .is_err()
            );
            assert!(
                tokio::time::timeout(Duration::from_millis(75), listener.recv())
                    .await
                    .is_err()
            );
            first.commit().await.unwrap();
            pending.await.unwrap()
        };
        assert_eq!(c.cursor.position(), 2);
        second.commit().await.unwrap();
        for appended in [a, c] {
            let notification = tokio::time::timeout(Duration::from_secs(2), listener.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(notification, appended.id.to_string());
        }
        drop(listener);

        // A duplicate is scoped to its workspace. Rollback left the other workspace at zero.
        let mut retry = connection.begin().await.unwrap();
        let replayed = log.append(&scope, event("once"), &mut retry).await.unwrap();
        assert_eq!(replayed.id, a.id);
        assert_eq!(replayed.cursor, a.cursor);
        assert!(a.inserted);
        assert!(!replayed.inserted);
        let b = log
            .append(&foreign, event("once"), &mut retry)
            .await
            .unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(b.cursor.position(), 1);
        retry.commit().await.unwrap();
        let data = connection
            .query("SELECT payload::text FROM workspace_events WHERE id = $1")
            .bind(a.id)
            .scalar::<String>()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&data).unwrap(),
            serde_json::json!({"x": 1})
        );
        assert!(
            connection
                .query("UPDATE workspace_events SET type = 'task.deleted' WHERE id = $1")
                .bind(a.id)
                .statement()
                .await
                .is_err()
        );
    })
    .await;
}

#[test]
fn causality_preserves_parent_and_checks_the_same_limit_as_append() {
    let log = EventLog::new(1);
    let parent = Uuid::new_v4();
    let chain = Causality::root().next(&log, Some(parent)).unwrap();
    assert_eq!(chain.depth(), 1);
    assert_eq!(chain.parent_event_id(), Some(parent));
    assert!(chain.next(&log, None).is_err());
}

#[laravel::test]
async fn event_and_log_rows_require_their_workspace(
    _app: laravel::testing::prelude::Application,
) -> laravel::Result<()> {
    use app::models::events::{WorkspaceEvent, WorkspaceEventLog};

    let owner = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO public.workspaces (id, name, slug)
         VALUES ({owner}, 'Owner', 'owner'), ({foreign}, 'Foreign', 'foreign')"
    )
    .statement()
    .await?;
    let owner_scope = WorkspaceScope::new(owner);
    let foreign_scope = WorkspaceScope::new(foreign);
    let log = EventLog::new(1);
    laravel::db::transaction(async |tx| {
        let mut too_deep = event("out-of-depth");
        too_deep.causality = Causality::from_event(Uuid::new_v4(), 2, None);
        assert!(log.append(&owner_scope, too_deep, tx).await.is_err());
        let entry = log.append_current(&owner_scope, event("test")).await?;
        assert_eq!(entry.cursor.position(), 1);
        assert!(
            foreign_scope
                .find::<WorkspaceEvent>(entry.id)
                .await?
                .is_none()
        );
        assert!(
            foreign_scope
                .find::<WorkspaceEventLog>(owner)
                .await?
                .is_none()
        );
        assert!(
            owner_scope
                .find::<WorkspaceEvent>(entry.id)
                .await?
                .is_some()
        );
        assert_eq!(
            owner_scope
                .find::<WorkspaceEventLog>(owner)
                .await?
                .unwrap()
                .position,
            1
        );
        Ok(())
    })
    .await
}
