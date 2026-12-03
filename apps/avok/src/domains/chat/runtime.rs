//! Chat authorization for mutations delegated to the agent runtime.

use laravel::str::Uuid;

use crate::models::runtime;

use super::{ChatAccess, not_found};

/// Cancel a response after checking the caller can still post to its channel.
/// Keep membership stable until the runtime's task transition commits.
pub async fn cancel_response_task(
    access: &ChatAccess<'_>,
    channel_id: &str,
    task_id: Uuid,
) -> laravel::Result<()> {
    let scope = access.scope();
    // Completion can post while it holds the runtime's workspace lock. Take
    // the same lock before the channel lock so cancellation cannot deadlock it.
    scope
        .serialize(async || {
            let (_, facts) = access.lock_readable(channel_id).await?;
            access.require_post(channel_id, facts)?;
            if !runtime::cancel_response_task(scope, channel_id, task_id).await? {
                return Err(not_found());
            }
            Ok(())
        })
        .await
}
