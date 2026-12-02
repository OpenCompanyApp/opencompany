//! Deny foreign keys and writes for each table and list ownership edge.

use app::models::{
    api_replays::RequestReceipt,
    changes::ChangeRecord,
    lists::{ListItem, ListItemCollaborator, ListItemComment, ListStatus, ListTemplate},
    tables::{DataTable, DataTableColumn, DataTableRow, DataTableRowVersion, DataTableView},
    workspace_scope::{ScopedChanges, ScopedModel, WorkspaceScope},
};
use laravel::{Result, str::Uuid, testing::prelude::Application};
use serde_json::json;

async fn denied<M: ScopedModel>(
    foreign: &WorkspaceScope,
    key: M::Key,
    change: ScopedChanges<M>,
) -> Result<()> {
    assert!(foreign.find::<M>(key.clone()).await?.is_none());
    assert_eq!(
        WorkspaceScope::update(foreign, key.clone(), change).await?,
        0
    );
    assert_eq!(WorkspaceScope::delete::<M>(foreign, key).await?, 0);
    Ok(())
}

#[laravel::test]
async fn table_schema_rows_and_versions_cannot_cross_workspaces(_app: Application) -> Result<()> {
    let own = Uuid::new_v4();
    let other = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO workspaces (id, name, slug) VALUES ({own}, 'Own', 'own'), ({other}, 'Other', 'other')"
    ).statement().await?;
    let scope = WorkspaceScope::new(own);
    let foreign = WorkspaceScope::new(other);
    let table = Uuid::new_v4();
    let column = Uuid::new_v4();
    let view = Uuid::new_v4();
    let row = Uuid::new_v4();
    let version = Uuid::new_v4();
    scope
        .create(
            table,
            (),
            ScopedChanges::default().set(DataTable::name, "Inventory")?,
        )
        .await?
        .unwrap();
    let column_fields = || -> Result<_> {
        ScopedChanges::default()
            .set(DataTableColumn::name, "Asset")?
            .set(DataTableColumn::r#type, "text")
    };
    scope
        .create(column, table, column_fields()?)
        .await?
        .unwrap();
    let view_fields = || ScopedChanges::default().set(DataTableView::name, "Cards");
    scope.create(view, table, view_fields()?).await?.unwrap();
    let row_fields =
        || ScopedChanges::default().set(DataTableRow::data, json!({column.to_string(): "Lamp"}));
    scope.create(row, table, row_fields()?).await?.unwrap();

    // Ownership follows the row FK. Even inconsistent historical metadata
    // must not make a version readable to the workspace named on its row.
    let version_fields = || -> Result<_> {
        ScopedChanges::default()
            .set(DataTableRowVersion::workspace_id, other.to_string())?
            .set(DataTableRowVersion::table_id, table)?
            .set(DataTableRowVersion::version_number, 1)?
            .set(DataTableRowVersion::data, json!({}))
    };
    scope
        .create(version, row, version_fields()?)
        .await?
        .unwrap();
    assert!(
        foreign
            .create(Uuid::new_v4(), table, column_fields()?)
            .await?
            .is_none()
    );
    assert!(
        foreign
            .create(Uuid::new_v4(), table, row_fields()?)
            .await?
            .is_none()
    );
    assert!(
        foreign
            .create(Uuid::new_v4(), table, view_fields()?)
            .await?
            .is_none()
    );
    assert!(
        foreign
            .create(Uuid::new_v4(), row, version_fields()?)
            .await?
            .is_none()
    );
    denied(
        &foreign,
        table,
        ScopedChanges::default().set(DataTable::name, "Foreign")?,
    )
    .await?;
    denied(&foreign, column, column_fields()?).await?;
    denied(&foreign, row, row_fields()?).await?;
    denied(&foreign, view, view_fields()?).await?;
    denied(&foreign, version, version_fields()?).await?;
    assert!(scope.find::<DataTableRowVersion>(version).await?.is_some());
    Ok(())
}

#[laravel::test]
async fn lists_comments_and_replay_claims_do_not_cross_workspaces(_app: Application) -> Result<()> {
    let own = Uuid::new_v4();
    let other = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO workspaces (id, name, slug) VALUES ({own}, 'Own', 'own'), ({other}, 'Other', 'other')"
    ).statement().await?;
    laravel::db::query!("INSERT INTO users (id,name,type) VALUES ('human','Human','human')")
        .statement()
        .await?;
    let scope = WorkspaceScope::new(own);
    let foreign = WorkspaceScope::new(other);
    let item = "project";
    scope
        .create(
            item.to_owned(),
            (),
            ScopedChanges::default()
                .set(ListItem::title, "Office")?
                .set(ListItem::description, "")?
                .set(ListItem::is_folder, true)?,
        )
        .await?
        .unwrap();
    let comment_fields = || -> Result<_> {
        ScopedChanges::default()
            .set(ListItemComment::author_id, "human")?
            .set(ListItemComment::content, "Reviewed")
    };
    scope
        .create("comment".to_owned(), item.to_owned(), comment_fields()?)
        .await?
        .unwrap();
    let collaborator_fields =
        || ScopedChanges::default().set(ListItemCollaborator::user_id, "human");
    scope
        .create(
            "collaborator".to_owned(),
            item.to_owned(),
            collaborator_fields()?,
        )
        .await?
        .unwrap();
    let status_fields = || -> Result<_> {
        ScopedChanges::default()
            .set(ListStatus::name, "Backlog")?
            .set(ListStatus::slug, "backlog")?
            .set(ListStatus::icon, "ph:circle")?
            .set(ListStatus::color, "neutral")
    };
    scope
        .create("status".to_owned(), (), status_fields()?)
        .await?
        .unwrap();
    let template_fields = || -> Result<_> {
        ScopedChanges::default()
            .set(ListTemplate::name, "Review")?
            .set(ListTemplate::default_title, "Review")?
            .set(ListTemplate::created_by_id, "human")
    };
    scope
        .create("template".to_owned(), (), template_fields()?)
        .await?
        .unwrap();
    let change = Uuid::new_v4();
    let change_fields = || -> Result<_> {
        ScopedChanges::default()
            .set(ChangeRecord::subject_type, "DataTableRow")?
            .set(ChangeRecord::subject_id, "record")?
            .set(ChangeRecord::operation, "created")
    };
    scope.create(change, (), change_fields()?).await?.unwrap();
    let replay_fields = || -> Result<_> {
        ScopedChanges::default()
            .set(RequestReceipt::payload_hash, "hash")?
            .set(RequestReceipt::status, 201_i32)?
            .set(RequestReceipt::body, json!({}))?
            .set(
                RequestReceipt::expires_at,
                "2026-12-03T00:00:00".parse::<laravel::time::civil::DateTime>()?,
            )
    };
    scope
        .create("receipt".to_owned(), (), replay_fields()?)
        .await?
        .unwrap();

    assert!(
        foreign
            .create(
                "foreign-comment".to_owned(),
                item.to_owned(),
                comment_fields()?
            )
            .await?
            .is_none()
    );
    assert!(
        foreign
            .create(
                "foreign-collaborator".to_owned(),
                item.to_owned(),
                collaborator_fields()?
            )
            .await?
            .is_none()
    );
    denied(
        &foreign,
        item.to_owned(),
        ScopedChanges::default().set(ListItem::title, "Foreign")?,
    )
    .await?;
    denied(&foreign, "comment".to_owned(), comment_fields()?).await?;
    denied(&foreign, "collaborator".to_owned(), collaborator_fields()?).await?;
    denied(&foreign, "status".to_owned(), status_fields()?).await?;
    denied(&foreign, "template".to_owned(), template_fields()?).await?;
    denied(&foreign, change, change_fields()?).await?;
    denied(&foreign, "receipt".to_owned(), replay_fields()?).await?;
    assert!(scope.find::<ListItem>(item.to_owned()).await?.is_some());
    Ok(())
}
