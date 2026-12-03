//! Supervise and bound disposable file workers. The server sends data and
//! installation limits, and accepts only a bounded, typed response.

use std::sync::{Arc, LazyLock};

use opencompany_render::RenderOutput;
use opencompany_sandbox::{ChildContext, PayloadError, Sandbox, SandboxError};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use vfs_shell::ShellError;

use crate::config::vfs::Settings;

pub(super) use super::file_worker_protocol::{
    Answer, Column, ColumnKind, InputKind, OutputFormat, Query, Relation, Rows,
};
use super::file_worker_protocol::{RENDER, SQL};

const MAX_ACTIVE: usize = 4;
static WORKERS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(MAX_ACTIVE)));

/// Bound combined worker RSS across concurrent shell invocations. The permit
/// belongs to the blocking job even if its async caller is cancelled.
pub(super) async fn worker<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, ShellError> + Send + 'static,
) -> Result<T, ShellError> {
    let permit = WORKERS
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| failed())?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        job()
    })
    .await
    .map_err(|_| failed())?
}

/// Fail closed when the platform cannot enforce the worker's isolation.
pub(super) fn sandbox(settings: &Settings) -> Result<Sandbox, ShellError> {
    let sandbox = Sandbox::new(settings.worker.clone())
        .with_payload(SQL, child_only)
        .with_payload(RENDER, child_only);
    // Each child applies the isolation contract itself before reading input.
    // Probe once for this binary path (including separate test workers).
    static VERIFIED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let key = format!("{:?}", settings.worker);
    let mut verified = VERIFIED.lock().map_err(|_| failed())?;
    if !verified.contains(&key) {
        let report = sandbox.probe(&settings.process).map_err(sandbox_error)?;
        if !report.gaps().is_empty() {
            return Err(failed());
        }
        verified.push(key);
    }
    Ok(sandbox)
}

/// The supervisor checks registered names only. None of the parser code
/// is linked through this adapter. Avok's binary provides the real entries.
fn child_only(_: &Value, _: &[u8], _: &ChildContext) -> Result<Value, PayloadError> {
    Err(PayloadError::new(
        "worker",
        "This payload only runs in the file worker.",
    ))
}

/// Run SQL with no in-process decode or fallback.
pub(super) async fn run_sql(
    settings: Settings,
    request: Query,
    input: Vec<u8>,
) -> Result<Answer, ShellError> {
    worker(move || {
        let sandbox = sandbox(&settings)?;
        let mut limits = settings.process;
        limits.wall_time_ms = limits.wall_time_ms.min(request.timeout_ms.max(1));
        limits.max_input_bytes = limits.max_input_bytes.min(request.input_bytes as u64);
        sandbox
            .run(SQL, &encode(&request)?, &input, &limits)
            .map_err(sandbox_error)
    })
    .await
}

/// Dispatch rendering without interpreting untrusted templates in the parent.
pub(super) async fn render(
    settings: Settings,
    format: String,
    input: Vec<u8>,
) -> Result<RenderOutput, ShellError> {
    worker(move || {
        let sandbox = sandbox(&settings)?;
        sandbox
            .run(
                RENDER,
                &json!({"format": format, "limits": settings.render}),
                &input,
                &settings.process,
            )
            .map_err(sandbox_error)
    })
    .await
}

fn encode(value: &impl Serialize) -> Result<Value, ShellError> {
    serde_json::to_value(value).map_err(|_| failed())
}

pub(super) fn sandbox_error(error: SandboxError) -> ShellError {
    match error {
        SandboxError::Payload(error) => {
            let code = match error.code.as_str() {
                "sql_limit" => "sql_limit",
                "render_failed" => "render_failed",
                _ => "invalid_request",
            };
            ShellError::new(code, error.message, error.data)
        }
        SandboxError::InputTooLarge { .. }
        | SandboxError::OutputTooLarge { .. }
        | SandboxError::MemoryLimit
        | SandboxError::CpuLimit
        | SandboxError::WallTimeout { .. } => ShellError::new(
            "worker_limit",
            "File worker resource limit exceeded.",
            json!({}),
        ),
        _ => failed(),
    }
}

fn failed() -> ShellError {
    ShellError::new(
        "worker_unavailable",
        "The confined file worker could not run.",
        json!({}),
    )
}
