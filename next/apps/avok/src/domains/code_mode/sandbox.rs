//! Agent-profile limits for the shared out-of-process Ruby guest.

use std::time::Duration;

use bowerbird_ruby_engine::{
    AsyncHost, Client, ClientError, Execution,
    protocol::{Limits, Request},
};

/// Bound the entire invocation including time spent waiting on host work.
pub const EXECUTION_BUDGET: Duration = Duration::from_secs(35);
/// A single callback can use only a portion of the invocation deadline.
pub const CALLBACK_BUDGET: Duration = Duration::from_secs(15);
/// Maximum serialized response handed back to a callback.
pub const CALLBACK_BYTES: usize = 2 * 1024 * 1024;

/// Construct a request from host-owned limits and a trusted capability list.
/// Validation compiles source with an empty catalog and zero callbacks.
pub fn request(id: &str, source: String, validate: bool, catalog: Vec<String>) -> Request {
    let mut request = Request::new(id, source);
    request.filename = "agent-code.rb".into();
    request.validate_only = validate;
    request.limits = Limits {
        memory_bytes: 32 * 1024 * 1024,
        instructions: 10_000_000,
        wall_ms: 45_000,
        cpu_ms: 1_000,
        source_bytes: 256 * 1024,
        result_bytes: 1024 * 1024,
        calls: if validate { 0 } else { 50 },
        log_bytes: 64 * 1024,
    };
    if !validate {
        request.catalog = catalog;
    }
    request
}

/// Run one guest attempt inside the caller's aggregate deadline. Dropping
/// the library future closes the control stream and the supervisor reaps Ruby.
pub async fn execute(
    client: &Client,
    request: Request,
    host: &impl AsyncHost,
    deadline: tokio::time::Instant,
) -> Result<Execution, ClientError> {
    tokio::time::timeout_at(deadline, client.execute_async(request, host))
        .await
        .map_err(|_| ClientError::DeadlineExceeded)?
}
