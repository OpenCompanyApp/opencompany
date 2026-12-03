//! Persist the memory planner's conversation checkpoint through a tenant scope.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use memory_core::compaction::SummaryRecord;

use crate::models::{
    chat,
    workspace_scope::{Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope},
};

use super::runs::agent_exists;

/// One agent's durable summary of a single conversation.
#[model(table = "conversation_summaries")]
pub(crate) struct ConversationSummary {
    id: Uuid,
    workspace_id: Uuid,
    channel_id: String,
    agent_id: String,
    pub(crate) summary: String,
    tokens_before: i32,
    tokens_after: i32,
    compaction_count: i32,
    flush_count: i32,
    messages_summarized: i32,
    last_message_id: Option<String>,
    compaction_failure_count: i32,
    last_compaction_failed_at: Option<Timestamp>,
    compaction_circuit_open_until: Option<Timestamp>,
    last_compaction_error: Option<String>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

impl ScopedModel for ConversationSummary {
    type Owner = Direct;
}

impl WorkspaceOwned for ConversationSummary {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

impl ConversationSummary {
    /// Convert the PHP-compatible row to a planner snapshot.
    pub(crate) fn record(&self) -> laravel::Result<SummaryRecord> {
        Ok(SummaryRecord {
            summary: self.summary.clone(),
            tokens_before: self.tokens_before.into(),
            tokens_after: self.tokens_after.into(),
            compaction_count: self.compaction_count.into(),
            flush_count: self.flush_count.into(),
            messages_summarized: self.messages_summarized.into(),
            last_message_id: self.last_message_id.clone(),
            compaction_failure_count: self.compaction_failure_count.into(),
            last_compaction_failed_at: self
                .last_compaction_failed_at
                .map(|timestamp| timestamp.to_string().parse())
                .transpose()?,
            compaction_circuit_open_until: self
                .compaction_circuit_open_until
                .map(|timestamp| timestamp.to_string().parse())
                .transpose()?,
            last_compaction_error: self.last_compaction_error.clone(),
        })
    }
}

/// Load a summary after the caller authorizes the agent's conversation.
pub(crate) async fn conversation_summary(
    scope: &WorkspaceScope,
    channel: &str,
    agent: &str,
) -> laravel::Result<Option<ConversationSummary>> {
    scope
        .query::<ConversationSummary>()
        .filter(ConversationSummary::channel_id.eq(channel))
        .filter(ConversationSummary::agent_id.eq(agent))
        .first()
        .await
}

/// Publish a checkpoint only if no other worker advanced it during inference.
/// The workspace lock serializes competing manual or queued compactions.
pub(crate) async fn save_summary(
    scope: &WorkspaceScope,
    channel: &str,
    agent: &str,
    expected: Option<&SummaryRecord>,
    updated: &SummaryRecord,
) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            if chat::lock_channel(scope, channel).await?.is_none()
                || !agent_exists(scope, agent).await?
            {
                return Ok(false);
            }
            let current = conversation_summary(scope, channel, agent).await?;
            if current
                .as_ref()
                .map(ConversationSummary::record)
                .transpose()?
                .as_ref()
                != expected
            {
                return Ok(false);
            }
            let now = Timestamp::now();
            let failure_time = updated
                .last_compaction_failed_at
                .map(|time| Timestamp::from_second(time.timestamp()))
                .transpose()?;
            let circuit = updated
                .compaction_circuit_open_until
                .map(|time| Timestamp::from_second(time.timestamp()))
                .transpose()?;
            let changes = ScopedChanges::default()
                .set(ConversationSummary::summary, updated.summary.clone())?
                .set(
                    ConversationSummary::tokens_before,
                    i32::try_from(updated.tokens_before)?,
                )?
                .set(
                    ConversationSummary::tokens_after,
                    i32::try_from(updated.tokens_after)?,
                )?
                .set(
                    ConversationSummary::compaction_count,
                    i32::try_from(updated.compaction_count)?,
                )?
                .set(
                    ConversationSummary::flush_count,
                    i32::try_from(updated.flush_count)?,
                )?
                .set(
                    ConversationSummary::messages_summarized,
                    i32::try_from(updated.messages_summarized)?,
                )?
                .set(
                    ConversationSummary::last_message_id,
                    updated.last_message_id.clone(),
                )?
                .set(
                    ConversationSummary::compaction_failure_count,
                    i32::try_from(updated.compaction_failure_count)?,
                )?
                .set(ConversationSummary::last_compaction_failed_at, failure_time)?
                .set(ConversationSummary::compaction_circuit_open_until, circuit)?
                .set(
                    ConversationSummary::last_compaction_error,
                    updated.last_compaction_error.clone(),
                )?
                .set(ConversationSummary::updated_at, now)?;
            if let Some(current) = current {
                return WorkspaceScope::update::<ConversationSummary>(scope, current.id, changes)
                    .await
                    .map(|count| count == 1);
            }
            Ok(WorkspaceScope::create::<ConversationSummary>(
                scope,
                Uuid::new_v4(),
                (),
                changes
                    .set(ConversationSummary::channel_id, channel)?
                    .set(ConversationSummary::agent_id, agent)?
                    .set(ConversationSummary::created_at, now)?,
            )
            .await?
            .is_some())
        })
        .await
}
