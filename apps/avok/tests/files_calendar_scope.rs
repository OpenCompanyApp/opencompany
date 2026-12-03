//! Every Files and Calendar table has a two-workspace ownership regression.

use app::models::{
    calendar::{CalendarAttendee, CalendarEvent, CalendarFeed},
    files::{WorkspaceFile, WorkspaceFileVersion},
    workspace_scope::{ScopedChanges, ScopedModel, WorkspaceScope},
    workspaces::WorkspaceDisk,
};
use laravel::{
    foundation::Application,
    str::Uuid,
    time::{Timestamp, tz::Offset},
};

#[path = "support/identity.rs"]
mod identity;

async fn concealed<M: ScopedModel>(
    owner: &WorkspaceScope,
    foreign: &WorkspaceScope,
    id: M::Key,
    change: ScopedChanges<M>,
) -> laravel::Result<()> {
    assert!(owner.find::<M>(id.clone()).await?.is_some());
    assert!(foreign.find::<M>(id.clone()).await?.is_none());
    assert_eq!(foreign.query::<M>().count().await?, 0);
    assert_eq!(foreign.update::<M>(id.clone(), change).await?, 0);
    assert_eq!(foreign.delete::<M>(id.clone()).await?, 0);
    assert!(owner.find::<M>(id).await?.is_some());
    Ok(())
}

#[laravel::test]
async fn calendar_series_attendees_and_subscriptions_are_workspace_scoped(
    _app: Application,
) -> laravel::Result<()> {
    let actor = "calendar-scope";
    let owner = WorkspaceScope::new(Uuid::new_v4());
    let foreign = WorkspaceScope::new(Uuid::new_v4());
    for workspace in [owner, foreign] {
        identity::actor_in_workspace(actor, workspace.id(), "admin").await?;
    }
    let event = Uuid::new_v4();
    owner
        .create::<CalendarEvent>(
            event,
            (),
            ScopedChanges::default()
                .set(CalendarEvent::title, "Owner calendar")?
                .set(
                    CalendarEvent::start_at,
                    Offset::UTC.to_datetime(Timestamp::now()),
                )?,
        )
        .await?;
    concealed(
        &owner,
        &foreign,
        event,
        ScopedChanges::default().set(CalendarEvent::title, "Foreign edit")?,
    )
    .await?;

    let rsvp = Uuid::new_v4();
    let draft = || ScopedChanges::default().set(CalendarAttendee::user_id, actor);
    assert!(
        foreign
            .create::<CalendarAttendee>(rsvp, event, draft()?)
            .await?
            .is_none()
    );
    assert!(
        owner
            .create::<CalendarAttendee>(rsvp, event, draft()?)
            .await?
            .is_some()
    );
    concealed(
        &owner,
        &foreign,
        rsvp,
        ScopedChanges::default().set(CalendarAttendee::status, "declined")?,
    )
    .await?;

    let feed = Uuid::new_v4();
    owner
        .create::<CalendarFeed>(
            feed,
            (),
            ScopedChanges::default()
                .set(CalendarFeed::user_id, actor)?
                .set(CalendarFeed::token, Uuid::new_v4().simple().to_string())?,
        )
        .await?;
    concealed(
        &owner,
        &foreign,
        feed,
        ScopedChanges::default().set(CalendarFeed::name, "Foreign edit")?,
    )
    .await
}

#[laravel::test]
async fn file_rows_disks_and_versions_are_workspace_scoped(
    _app: Application,
) -> laravel::Result<()> {
    let actor = "files-scope";
    let owner = WorkspaceScope::new(Uuid::new_v4());
    let foreign = WorkspaceScope::new(Uuid::new_v4());
    for workspace in [owner, foreign] {
        identity::actor_in_workspace(actor, workspace.id(), "admin").await?;
    }
    let disk = Uuid::new_v4().to_string();
    owner
        .create::<WorkspaceDisk>(
            disk.clone(),
            (),
            ScopedChanges::default()
                .set(WorkspaceDisk::name, "Private")?
                .set(WorkspaceDisk::driver, "local")?,
        )
        .await?;
    concealed(
        &owner,
        &foreign,
        disk.clone(),
        ScopedChanges::default().set(WorkspaceDisk::name, "Foreign edit")?,
    )
    .await?;

    let file = Uuid::new_v4().to_string();
    owner
        .create::<WorkspaceFile>(
            file.clone(),
            (),
            ScopedChanges::default()
                .set(WorkspaceFile::name, "Owner file")?
                .set(WorkspaceFile::owner_id, actor)?
                .set(WorkspaceFile::workspace_disk_id, &disk)?,
        )
        .await?;
    concealed(
        &owner,
        &foreign,
        file.clone(),
        ScopedChanges::default().set(WorkspaceFile::name, "Foreign edit")?,
    )
    .await?;

    let version = Uuid::new_v4();
    owner
        .create::<WorkspaceFileVersion>(
            version,
            (),
            ScopedChanges::default()
                .set(WorkspaceFileVersion::workspace_file_id, &file)?
                .set(WorkspaceFileVersion::version_number, 1)?
                .set(WorkspaceFileVersion::name, "Owner file")?
                .set(WorkspaceFileVersion::content, "private")?
                .set(WorkspaceFileVersion::content_hash, "fixture-hash")?,
        )
        .await?;
    concealed(
        &owner,
        &foreign,
        version,
        ScopedChanges::default().set(WorkspaceFileVersion::content, "Foreign edit")?,
    )
    .await?;

    Ok(())
}
