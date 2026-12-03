//! Telegram digest built-in handler. A routine slot selects a workspace and
//! the digest checks each subscription's schedule, identity and lane.

use laravel::{
    str::Uuid,
    time::{Span, Timestamp, civil::Time, tz::TimeZone},
};
use opencompany_channels::ConversationKind;

use super::{
    deliver,
    settings::{ChatAdapterSettings, StoredSettings},
};
use crate::{
    domains::{chat::ChatAccess, events::Causality, routines::builtins::BuiltinRoutine},
    http::auth::AuthorizedWorkspace,
    models::{chat, global_tables, routines::Routine, telegram, workspace_scope::WorkspaceScope},
};

/// Identifier used by the built-in routines registry and existing PHP records.
pub const ROUTINE: &str = "telegram.digest";

/// Stage workspace digest deliveries with the routine's slot transaction.
pub(crate) struct TelegramDigest;

#[async_trait::async_trait]
impl BuiltinRoutine for TelegramDigest {
    async fn stage(
        &self,
        scope: &WorkspaceScope,
        _: &Routine,
        _: Causality,
    ) -> laravel::Result<()> {
        run_due(scope, Timestamp::now()).await
    }
}

/// Queue a digest once per eligible subscription and local calendar window.
/// Routines supply their trusted workspace. The delivery worker revalidates
/// lane placement and identity before transmitting any summary.
pub async fn run_due(scope: &WorkspaceScope, now: Timestamp) -> laravel::Result<()> {
    for sub in telegram::digest_subscriptions(scope).await? {
        let local_time = sub
            .filters
            .as_ref()
            .and_then(|filters| filters["time"].as_str());
        let Some((window, start)) = window(now, sub.schedule.as_deref(), &sub.timezone, local_time)
        else {
            continue;
        };
        let Ok(lane_id) = Uuid::parse_str(&sub.scope_id) else {
            continue;
        };
        scope
            .serialize(async || {
                let Some(lane) = telegram::conversation(scope, lane_id)
                    .await?
                    .filter(|lane| {
                        lane.active() && lane.integration_setting_id == sub.integration_setting_id
                    })
                else {
                    return Ok(());
                };
                let Some(channel) = lane.channel_id.as_ref() else {
                    return Ok(());
                };
                if lane.destination().kind != ConversationKind::Direct {
                    return Ok(());
                }
                let Some(connection) = StoredSettings
                    .connection(scope, &lane.integration_setting_id)
                    .await?
                    .filter(|connection| connection.config.permits(&lane.chat_id))
                else {
                    return Ok(());
                };
                let Some(human) = global_tables::telegram_identity(&lane.chat_id).await? else {
                    return Ok(());
                };
                let workspace = match AuthorizedWorkspace::read_for_human(&human, scope.id()).await
                {
                    Ok(workspace) => workspace,
                    Err(error) if matches!(error.status().as_u16(), 403 | 404) => return Ok(()),
                    Err(error) => return Err(error),
                };
                match ChatAccess::human(&workspace, &human)
                    .readable_channel(channel)
                    .await
                {
                    Ok(_) => {}
                    Err(error) if matches!(error.status().as_u16(), 403 | 404) => return Ok(()),
                    Err(error) => return Err(error),
                };
                let summary =
                    chat::status_counts(scope, std::slice::from_ref(channel), start).await?;
                let text = format!(
                    "Telegram digest\nNew messages: {}\nCompleted tasks: {}\nPending approvals: {}",
                    summary.messages_today, summary.tasks_today, summary.pending_approvals
                );
                let key = format!("digest:{}:{window}", sub.id);
                deliver::record_digest(scope, &connection.id, &key, &lane, channel, &human, text)
                    .await?;
                Ok(())
            })
            .await?;
    }
    Ok(())
}

/// Use the subscription's calendar, including daylight-saving transitions.
/// Advancing time within one local day or week keeps the same idempotency key.
fn window(
    now: Timestamp,
    schedule: Option<&str>,
    timezone: &str,
    when: Option<&str>,
) -> Option<(String, Timestamp)> {
    let tz = TimeZone::get(timezone).ok()?;
    let local = tz.to_datetime(now);
    let time = when.unwrap_or("09:00").parse::<Time>().ok()?;
    if local.time() < time {
        return None;
    }
    let start = match schedule {
        Some("off") => return None,
        Some("weekly") => local
            .date()
            .checked_sub(Span::new().days(i64::from(local.weekday().to_monday_zero_offset())))
            .ok()?,
        _ => local.date(),
    };
    Some((
        start.to_string(),
        tz.to_timestamp(start.at(0, 0, 0, 0)).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::window;

    #[test]
    fn timezone_and_week_boundary_define_digest_identity() {
        let early = "2026-03-30T06:59:00Z".parse().unwrap();
        let due = "2026-03-30T07:00:00Z".parse().unwrap();
        // Brussels jumps to UTC+2 the previous day.
        assert!(window(early, Some("weekly"), "Europe/Brussels", None).is_none());
        let (key, start) = window(due, Some("weekly"), "Europe/Brussels", None).unwrap();
        assert_eq!(key, "2026-03-30");
        assert_eq!(start.to_string(), "2026-03-29T22:00:00Z");
        assert!(window(due, Some("off"), "Europe/Brussels", None).is_none());
    }
}
