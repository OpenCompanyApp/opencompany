//! Seed independent light and dark browser workflows for Files and Calendar.

use laravel::time::{Span, Timestamp, tz::Offset};
use serde_json::json;

use crate::{
    domains::{calendar::EventDraft, files},
    http::auth::AuthorizedWorkspace,
};

/// Match the PHP FilesCalendarSeeder fixtures and refresh the event window on rerun.
pub(super) async fn seed(workspace: &AuthorizedWorkspace, owner: &str) -> laravel::Result<()> {
    let scope = workspace.scope();
    let tomorrow = Offset::UTC
        .to_datetime(Timestamp::now())
        .date()
        .checked_add(Span::new().days(1))?;
    for mode in ["Light", "Dark"] {
        files::create_folder(scope, owner, &format!("Project files ({mode})"), None, None).await?;
        let title = format!("Planning session ({mode})");
        let fields = json!({
            "title": title,
            "start_at": format!("{tomorrow}T12:00:00Z"),
            "end_at": format!("{tomorrow}T13:00:00Z"),
            "color": "blue"
        });
        let input = fields
            .as_object()
            .ok_or_else(|| laravel::Error::msg("Event fixture must be an object."))?;
        let id = crate::models::calendar::seed_event_id(scope, &title).await?;
        let draft = EventDraft::parse(scope, input, id.is_none()).await?;
        draft.save(scope, id, owner).await?;
    }
    Ok(())
}
