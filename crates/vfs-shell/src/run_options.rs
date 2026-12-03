//! Invocation controls and replay receipts kept outside persistent shell state.

use serde::{Deserialize, Serialize};

/// Whether mutations target the normal workspace view or a preview overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Use the host's normal governed mutation path.
    #[default]
    Apply,
    /// Stage intended changes in a disposable, read-your-writes overlay.
    DryRun,
}

/// Host-supplied controls for one execution.
#[derive(Clone, Copy, Default)]
pub struct ExecutionOptions<'a> {
    /// Select normal execution or an isolated preview.
    pub mode: ExecutionMode,
    /// Adapter-owned continuation supplied by the caller.
    pub cursor: Option<&'a str>,
    /// Receipts the host has verified against the workspace, actor and exact
    /// batch identity. Successful apply receipts are eligible only after the
    /// host durably applies the corresponding effects.
    pub resume: &'a [ItemReceipt],
}

/// Outcome of an item inside a resumable batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ItemOutcome {
    /// The item completed successfully.
    Ok,
    /// The item returned an error.
    Failed,
    /// The item was skipped.
    Skipped {
        /// An accepted receipt proves prior success.
        previously_succeeded: bool,
    },
    /// A policy gate requires approval.
    NeedsApproval,
}

/// One item outcome, keyed by its stable identity within the batch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemReceipt {
    /// Stable caller-defined item identity, including its batch stage.
    pub key: String,
    /// Preview receipts never authorize skipping in an apply run.
    pub mode: ExecutionMode,
    /// Outcome in this run.
    #[serde(flatten)]
    pub outcome: ItemOutcome,
    /// Stable domain error code when the item failed or paused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

impl ItemReceipt {
    pub(crate) fn proves_success(&self) -> bool {
        self.mode == ExecutionMode::Apply
            && matches!(
                self.outcome,
                ItemOutcome::Ok
                    | ItemOutcome::Skipped {
                        previously_succeeded: true
                    }
            )
    }
}

/// One staged change suitable for an app preview.
#[derive(Clone, Debug, Serialize)]
pub struct IntendedChange {
    /// Normalized virtual path.
    pub path: String,
    /// Operation identifier such as overwrite, patch, or trash.
    pub operation: String,
    /// Stable key of the active batch item, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_key: Option<String>,
    /// Before/after bytes or a diff.
    pub detail: ChangeDetail,
}

/// Evidence describing the effect of one staged mutation.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum ChangeDetail {
    /// Exact byte snapshots. An absent value represents a missing file.
    BeforeAfter {
        /// Bytes before this mutation.
        old: Option<Vec<u8>>,
        /// Bytes after this mutation.
        new: Option<Vec<u8>>,
    },
    /// Adapter-produced diff.
    Diff {
        /// Text describing the change.
        text: String,
    },
}
