//! App-owned Telegram pipeline. The channel crate owns protocol verification,
//! rendering and Bot API I/O, while Avok owns tenancy, scheduling and receipts.

mod approval_panel;
pub(crate) mod approvals;
pub mod batch;
pub mod deliver;
pub mod digest;
mod docs_panel;
pub(crate) mod drafts;
pub(crate) mod link;
mod media;
pub(crate) mod mini_app;
pub(crate) mod operations;
mod receipt;
mod route;
pub(crate) mod settings;
pub(crate) mod setup;
pub(crate) mod verify;

use crate::models::{telegram, workspace_scope::WorkspaceScope};
use settings::{ChatAdapterSettings, StoredSettings};

/// Reconcile committed work after a queue publishing failure or interrupted worker.
pub(crate) async fn reconcile() -> laravel::Result<()> {
    for connection in StoredSettings.candidates().await? {
        let scope = WorkspaceScope::new(connection.workspace);
        for row in telegram::due_receipts(&scope, &connection.id).await? {
            receipt::ProcessReceipt {
                workspace: scope.id(),
                id: row.id,
            }
            .dispatch()
            .await?;
        }
        for id in telegram::due_media(&scope, &connection.id).await? {
            media::EnrichTelegramMedia {
                workspace: scope.id(),
                id,
            }
            .dispatch()
            .await?;
        }
        for row in telegram::due_deliveries(&scope, &connection.id).await? {
            deliver::SendDelivery {
                workspace: scope.id(),
                id: row.id,
            }
            .dispatch()
            .await?;
        }
    }
    Ok(())
}
