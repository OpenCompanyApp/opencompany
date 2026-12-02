//! Permission-filtered message transcript projections. VFS callers use the
//! existing chat access intersection on both listing and content reads.

use laravel::time::{Timestamp, civil::Date, tz::TimeZone};

use crate::models::{chat, workspaces};

use super::ChatAccess;

/// Return the newest transcript dates, up to the caller's bounded scan limit.
pub(crate) async fn transcript_days(
    access: &ChatAccess<'_>,
    channel: &str,
    limit: usize,
) -> laravel::Result<Vec<Date>> {
    access.readable_channel(channel).await?;
    let mut results = Vec::new();
    let mut before = None;
    for _ in 0..limit {
        let Some(timestamp) =
            chat::latest_transcript_timestamp(access.scope(), channel, before).await?
        else {
            break;
        };
        let day = TimeZone::UTC.to_datetime(timestamp).date();
        before = Some(midnight(day)?);
        results.push(day);
    }
    Ok(results)
}

/// Render complete chronological messages in one UTC day. The original source
/// text is untrusted. Resolved author names come only from the same workspace.
pub(crate) async fn transcript(
    access: &ChatAccess<'_>,
    channel: &str,
    day: Date,
    after: Option<(Timestamp, &str)>,
    limit: usize,
) -> laravel::Result<Vec<TranscriptRecord>> {
    access.readable_channel(channel).await?;
    let end = midnight(day.tomorrow()?)?;
    let messages =
        chat::transcript_messages(access.scope(), channel, midnight(day)?, end, after, limit)
            .await?;
    let ids = messages
        .iter()
        .map(|message| message.author_id.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let names = workspaces::participants(access.scope(), &ids.into_iter().collect::<Vec<_>>())
        .await?
        .into_iter()
        .map(|participant| (participant.id, participant.name))
        .collect::<std::collections::BTreeMap<_, _>>();
    Ok(messages
        .into_iter()
        .map(|message| {
            let time = TimeZone::UTC.to_datetime(message.timestamp).time();
            let name = names
                .get(&message.author_id)
                .map_or("Unknown", String::as_str);
            TranscriptRecord {
                text: format!("[{time:.0}] {name}: {}", message.content),
                timestamp: message.timestamp,
                id: message.id,
            }
        })
        .collect())
}

/// One complete message with the stable position needed for continuation.
pub(crate) struct TranscriptRecord {
    pub text: String,
    pub timestamp: Timestamp,
    pub id: String,
}

fn midnight(day: Date) -> laravel::Result<Timestamp> {
    Ok(TimeZone::UTC.to_timestamp(day.at(0, 0, 0, 0))?)
}
