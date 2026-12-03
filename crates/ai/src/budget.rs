//! Optional admission and accounting callbacks. The caller owns workspace and run
//! policy, atomic reservation, persistence, and provider reconciliation.

use crate::{Pricing, ResponseMetadata, Usage};
use std::fmt;

/// The billable operation being attempted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetOperation {
    Chat,
    Embedding,
    Rerank,
}

/// Redacted preflight information for one outgoing request.
#[derive(Clone, Debug)]
pub struct BudgetEstimate {
    pub operation: BudgetOperation,
    pub provider: String,
    pub model: String,
    /// Approximate cost from catalog rates. A missing estimate denotes unknown cost.
    /// The caller can refuse unknown pricing or apply its own reservation policy.
    pub cost_usd: Option<f64>,
}

/// Provider information received for an admitted request, including partial usage.
#[derive(Clone, Debug, Default)]
pub struct BudgetActual {
    pub usage: Option<Usage>,
    pub search_units: Option<u64>,
    pub metadata: ResponseMetadata,
    /// Provider-reported USD when available, otherwise a catalog cost for reported usage.
    /// Missing data can require reconciliation, particularly after a failed request.
    pub cost_usd: Option<f64>,
    /// True when the transport decoded and validated a complete result.
    pub completed: bool,
}

/// The caller declined to reserve budget for this request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetDenied;

impl fmt::Display for BudgetDenied {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AI request refused by budget policy")
    }
}

impl std::error::Error for BudgetDenied {}

/// Reserve budget before transmission. Bind an implementation to the current
/// workspace and run and reserve atomically if requests can execute concurrently.
/// Callbacks run synchronously, including on stream drop, so keep them brief.
pub trait BudgetHook: Send + Sync {
    fn before_request(
        &self,
        estimate: &BudgetEstimate,
    ) -> Result<Box<dyn BudgetReservation>, BudgetDenied>;
}

/// Correlates the charge with its specific admission across concurrent requests.
pub trait BudgetReservation: Send {
    /// Settle once on success, failure, or cancellation. An incomplete result may
    /// already have been billed. Missing usage never implies zero spend.
    fn after_request(self: Box<Self>, actual: BudgetActual);
}

/// Owns the reservation for the entire HTTP attempt and lazy stream lifetime.
pub(crate) struct PendingBudget {
    reservation: Option<Box<dyn BudgetReservation>>,
    pricing: Option<Pricing>,
    pub(crate) actual: BudgetActual,
}

impl PendingBudget {
    pub(crate) fn new(reservation: Box<dyn BudgetReservation>, pricing: Option<Pricing>) -> Self {
        Self {
            reservation: Some(reservation),
            pricing,
            actual: BudgetActual::default(),
        }
    }

    /// Settle before publishing a completed result to the caller.
    pub(crate) fn complete(mut self) {
        self.actual.completed = true;
    }
}

impl Drop for PendingBudget {
    fn drop(&mut self) {
        if let Some(reservation) = self.reservation.take() {
            self.actual.cost_usd = self
                .actual
                .metadata
                .actual_cost_usd
                .or_else(|| self.pricing.as_ref()?.estimate(self.actual.usage?));
            reservation.after_request(std::mem::take(&mut self.actual));
        }
    }
}
