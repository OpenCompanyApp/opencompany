//! Repository test template. Exercise the same keys in two workspaces and check
//! that denied writes have no effect before testing the authorized operation.

use app::models::{
    tables::{DataTable, DataTableView},
    workspace_scope::{ScopedChanges, WorkspaceScope},
    workspaces::WorkspaceDisk,
};
use laravel::{str::Uuid, testing::prelude::Application};

async fn workspaces() -> laravel::Result<(WorkspaceScope, WorkspaceScope)> {
    let owner = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO public.workspaces (id, name, slug)
         VALUES ({owner}, 'Owner', 'owner'), ({foreign}, 'Foreign', 'foreign')"
    )
    .statement()
    .await?;
    Ok((WorkspaceScope::new(owner), WorkspaceScope::new(foreign)))
}

#[laravel::test]
async fn direct_ownership_is_enforced_for_reads_and_writes(
    _app: Application,
) -> laravel::Result<()> {
    let (owner, foreign) = workspaces().await?;
    let key = "test-disk".to_owned();
    let disk = owner
        .create::<WorkspaceDisk>(
            key.clone(),
            (),
            ScopedChanges::default()
                .set(WorkspaceDisk::name, "Owner disk")?
                .set(WorkspaceDisk::driver, "local")?,
        )
        .await?
        .unwrap();
    assert_eq!(disk.workspace_id, owner.id());
    assert!(
        ScopedChanges::default()
            .set(WorkspaceDisk::workspace_id, foreign.id())
            .is_err()
    );
    assert!(
        ScopedChanges::default()
            .set(WorkspaceDisk::id, "different-key")
            .is_err()
    );

    // OR is grouped inside the added filter and cannot widen the owner match.
    assert!(
        !foreign
            .query::<WorkspaceDisk>()
            .filter(WorkspaceDisk::id.eq(key.as_str()) | WorkspaceDisk::name.eq("Owner disk"))
            .exists()
            .await?
    );
    assert!(foreign.find::<WorkspaceDisk>(key.clone()).await?.is_none());
    assert_eq!(
        foreign
            .update::<WorkspaceDisk>(
                key.clone(),
                ScopedChanges::default().set(WorkspaceDisk::name, "Foreign edit")?
            )
            .await?,
        0
    );
    assert_eq!(foreign.delete::<WorkspaceDisk>(key.clone()).await?, 0);
    assert_eq!(
        owner
            .find::<WorkspaceDisk>(key.clone())
            .await?
            .unwrap()
            .name,
        "Owner disk"
    );

    assert_eq!(
        owner
            .update::<WorkspaceDisk>(
                key.clone(),
                ScopedChanges::default().set(WorkspaceDisk::name, "Owner edit")?
            )
            .await?,
        1
    );
    assert_eq!(
        owner
            .find::<WorkspaceDisk>(key.clone())
            .await?
            .unwrap()
            .name,
        "Owner edit"
    );
    assert_eq!(owner.delete::<WorkspaceDisk>(key).await?, 1);
    Ok(())
}

#[laravel::test]
async fn child_ownership_is_enforced_through_the_parent(_app: Application) -> laravel::Result<()> {
    let (owner, foreign) = workspaces().await?;
    let parent = Uuid::new_v4();
    owner
        .create::<DataTable>(
            parent,
            (),
            ScopedChanges::default().set(DataTable::name, "Records")?,
        )
        .await?;

    let key = Uuid::new_v4();
    let view = || ScopedChanges::default().set(DataTableView::name, "Owner view");
    assert!(
        foreign
            .create::<DataTableView>(key, parent, view()?)
            .await?
            .is_none()
    );
    assert!(
        owner
            .create::<DataTableView>(key, Uuid::new_v4(), view()?)
            .await?
            .is_none()
    );
    assert_eq!(
        owner
            .create::<DataTableView>(key, parent, view()?)
            .await?
            .unwrap()
            .table_id,
        parent
    );
    assert!(
        ScopedChanges::default()
            .set(DataTableView::table_id, Uuid::new_v4())
            .is_err()
    );

    assert!(foreign.query::<DataTableView>().get().await?.is_empty());
    assert!(foreign.find::<DataTableView>(key).await?.is_none());
    assert_eq!(
        foreign
            .update::<DataTableView>(
                key,
                ScopedChanges::default().set(DataTableView::name, "Foreign edit")?
            )
            .await?,
        0
    );
    assert_eq!(foreign.delete::<DataTableView>(key).await?, 0);
    assert_eq!(
        owner.find::<DataTableView>(key).await?.unwrap().name,
        "Owner view"
    );

    assert_eq!(
        owner
            .update::<DataTableView>(
                key,
                ScopedChanges::default().set(DataTableView::name, "Owner edit")?
            )
            .await?,
        1
    );
    assert_eq!(
        owner.find::<DataTableView>(key).await?.unwrap().name,
        "Owner edit"
    );
    assert_eq!(owner.delete::<DataTableView>(key).await?, 1);
    Ok(())
}
