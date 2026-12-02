//! Single-turn AI transport for OpenCompany. The caller owns authorization, credentials,
//! network policy, tool execution, retries and the durable usage ledger.

mod budget;
mod catalog;
mod client;
mod error;
mod framing;
mod ollama_pull;
mod types;
mod wire;

pub use budget::*;
pub use catalog::*;
pub use client::*;
pub use error::*;
pub use ollama_pull::{PullProgress, PullStream};
pub use types::*;
