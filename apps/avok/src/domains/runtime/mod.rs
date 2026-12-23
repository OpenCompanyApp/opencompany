//! Queued model turns and governed tool execution.

/// Repair expired leases with the same workspace boundary as queued work.
pub(crate) async fn reconcile_runs() -> laravel::Result<()> {
    let queue_ready = laravel::resolve::<worker::RuntimeWorker>().await.is_ok();
    for scope in crate::models::runtime::running_scopes().await? {
        crate::models::runtime::reconcile(&scope).await?;
        if queue_ready {
            for id in crate::models::runtime::dispatch_due(&scope).await? {
                worker::ProcessAgentRun::publish(&scope, id).await?;
            }
        }
    }
    Ok(())
}

pub mod tools;

pub mod providers;

pub mod turns;

mod failure;
pub(crate) mod lease;
mod realtime;
pub mod worker;

pub mod chat_tools;
pub mod prompt;

pub mod approvals;
pub(crate) mod imported_approvals;

pub(crate) mod app_host;
pub(crate) use app_host::{plan_message_replies, plan_verified_message_replies};

mod compaction;
pub use compaction::{CompactionModel, CompactionResult, compact_channel};
