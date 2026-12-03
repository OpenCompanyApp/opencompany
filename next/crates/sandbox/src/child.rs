//! The hidden child entry: what the host binary does when it is re-executed.
//!
//! The supervisor starts the worker as
//!
//! ```text
//! <worker> __oc-sandbox <payload>
//! ```
//!
//! with a cleared environment that carries only the limits and the supervisor's process
//! id, stdin and stdout as the protocol pipes and stderr as a diagnostics pipe. The host
//! routes that invocation here from the first line of `main`:
//!
//! ```no_run
//! let registry = opencompany_sandbox::Registry::new();
//! if opencompany_sandbox::is_child_invocation() {
//!     opencompany_sandbox::run_child(&registry);
//! }
//! ```
//!
//! The sequence inside is fixed. Limits are read from the trusted environment and
//! validated, every isolation layer is applied ([`crate::isolation::enter`]), and only
//! then is the first byte read from stdin. A child that cannot isolate itself exits
//! with a dedicated code before touching the input. The payload runs under
//! [`std::panic::catch_unwind`] so that a parser bug comes back as a typed payload error
//! instead of a bare exit code, and the response is written straight to the descriptor
//! so nothing is lost when the process exits.
//!
//! A binary that does not route the subcommand here answers with an ordinary exit code
//! and no response; the supervisor reports that as [`crate::SandboxError::WorkerExited`].

use crate::isolation::{self, EXIT_PROTOCOL};
use crate::limits::Limits;
use crate::payload::{ChildContext, PayloadError, PayloadFn, Registry};
use crate::protocol::{self, FRAME_HEADER_BYTES, MAX_HEADER_BYTES, Response, codes};
use serde_json::Value;
use std::fmt;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

/// The hidden subcommand. Double underscore: no command-line parser shows it and no
/// user-facing command collides with it.
pub const CHILD_SUBCOMMAND: &str = "__oc-sandbox";

/// Environment variable carrying the limits as JSON. The environment is cleared first,
/// so nothing else the host process held (database URLs, API keys) reaches the child.
pub const LIMITS_ENV: &str = "OC_SANDBOX_LIMITS";

/// Environment variable carrying the supervisor's process id, checked by the child
/// before it relies on the parent-death signal.
pub const PARENT_PID_ENV: &str = "OC_SANDBOX_PARENT_PID";

/// Environment variable set by the child itself when it had to re-execute to shake off
/// inherited descriptors; carries how many it closed. See [`crate::isolation`].
pub const DESCRIPTORS_CLOSED_ENV: &str = "OC_SANDBOX_DESCRIPTORS_CLOSED";

/// Largest panic message carried back; the rest is document noise.
const PANIC_MESSAGE_CHARS: usize = 1024;

/// Exit code of a child that completed the protocol, whether or not the payload failed.
const EXIT_OK: i32 = 0;

/// Whether this process was started by a sandbox supervisor.
pub fn is_child_invocation() -> bool {
    matches!(std::env::args_os().nth(1), Some(arg) if arg == CHILD_SUBCOMMAND)
}

/// Runs one request as the sandboxed child and exits. Never returns: the process belongs
/// to the supervisor from the first line, and returning into the host's `main` would
/// start the application a second time inside the sandbox.
pub fn run_child(registry: &Registry) -> ! {
    let code = match serve(registry) {
        Ok(code) => code,
        Err(failure) => {
            eprintln!("oc-sandbox: {failure}");
            failure.exit_code
        }
    };
    std::process::exit(code)
}

/// A protocol failure on the child side: the supervisor sent something the contract does
/// not allow, or the environment was not what the supervisor writes.
struct ChildFailure {
    exit_code: i32,
    message: String,
}

impl ChildFailure {
    fn protocol(message: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_PROTOCOL,
            message: message.into(),
        }
    }
}

impl fmt::Display for ChildFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

fn serve(registry: &Registry) -> Result<i32, ChildFailure> {
    let payload_name = std::env::args_os()
        .nth(2)
        .and_then(|arg| arg.into_string().ok())
        .ok_or_else(|| ChildFailure::protocol("missing payload name"))?;
    let payload = registry
        .get(&payload_name)
        .ok_or_else(|| ChildFailure::protocol(format!("unknown payload `{payload_name}`")))?;
    let limits = read_limits()?;
    let parent_pid = read_parent_pid()?;
    let failed = |failure: isolation::IsolationFailure| ChildFailure {
        exit_code: failure.exit_code,
        message: failure.to_string(),
    };
    // Descriptor hygiene comes first and may replace the process image; see
    // `isolation::close_descriptors`. Everything after it is isolated before any
    // input is read.
    let descriptors_closed = isolation::close_descriptors().map_err(failed)?;
    let report = isolation::enter(&limits, parent_pid, descriptors_closed, payload.threads)
        .map_err(failed)?;
    let args: Value = serde_json::from_slice(&read_frame(MAX_HEADER_BYTES)?).map_err(|error| {
        ChildFailure::protocol(format!("arguments are not valid JSON: {error}"))
    })?;
    let input = read_frame(limits.max_input_bytes)?;
    let context = ChildContext { limits };
    let outcome = run_payload(payload.run, &args, &input, &context);
    let response = match outcome {
        Ok(result) => Response::ok(result, report),
        Err(error) => Response::failed(error, report),
    };
    write_response(&response, report, limits.max_output_bytes)
}

fn read_limits() -> Result<Limits, ChildFailure> {
    let raw = std::env::var(LIMITS_ENV)
        .map_err(|_| ChildFailure::protocol(format!("{LIMITS_ENV} is not set")))?;
    let limits: Limits = serde_json::from_str(&raw)
        .map_err(|error| ChildFailure::protocol(format!("{LIMITS_ENV} is not valid: {error}")))?;
    limits
        .validate()
        .map_err(|error| ChildFailure::protocol(error.to_string()))?;
    Ok(limits)
}

fn read_parent_pid() -> Result<i32, ChildFailure> {
    let raw = std::env::var(PARENT_PID_ENV)
        .map_err(|_| ChildFailure::protocol(format!("{PARENT_PID_ENV} is not set")))?;
    raw.parse()
        .map_err(|_| ChildFailure::protocol(format!("{PARENT_PID_ENV} is not a process id")))
}

/// Reads exactly one length-prefixed frame from stdin: the four length bytes, then
/// precisely that many payload bytes and not one more, because the next frame follows
/// immediately. The cap refuses the frame, and bounds the allocation, before the
/// declared length is trusted.
fn read_frame(cap: u64) -> Result<Vec<u8>, ChildFailure> {
    let stdin = io::stdin();
    let mut header = [0u8; FRAME_HEADER_BYTES];
    read_exact(&stdin, &mut header)?;
    let len = usize::try_from(u32::from_be_bytes(header)).unwrap_or(usize::MAX);
    if len as u64 > cap {
        return Err(ChildFailure::protocol(format!(
            "frame of {len} bytes exceeds the {cap}-byte cap"
        )));
    }
    let mut frame = vec![0u8; len];
    read_exact(&stdin, &mut frame)?;
    Ok(frame)
}

/// Fills `buffer` from stdin. A short read is not the end: pipes hand over whatever
/// they hold. End of stream inside the buffer is a protocol failure.
fn read_exact(stdin: &io::Stdin, mut buffer: &mut [u8]) -> Result<(), ChildFailure> {
    while !buffer.is_empty() {
        let read = rustix::io::read(stdin, &mut buffer[..]).map_err(|errno| {
            ChildFailure::protocol(format!("stdin read failed: {}", io::Error::from(errno)))
        })?;
        if read == 0 {
            return Err(ChildFailure::protocol("stdin closed inside a frame"));
        }
        buffer = &mut buffer[read..];
    }
    Ok(())
}

/// Runs the payload with panics converted into a payload error. The hook keeps the
/// panic text (and echoes it to stderr for logs) so a parser bug is reported with its
/// location instead of as an unexplained exit.
fn run_payload(
    payload: PayloadFn,
    args: &Value,
    input: &[u8],
    context: &ChildContext,
) -> Result<Value, PayloadError> {
    let captured = Arc::new(Mutex::new(None::<String>));
    let previous = panic::take_hook();
    {
        let captured = Arc::clone(&captured);
        panic::set_hook(Box::new(move |info| {
            let text = panic_text(info);
            eprintln!("oc-sandbox: payload panicked: {text}");
            if let Ok(mut slot) = captured.lock() {
                *slot = Some(text);
            }
        }));
    }
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| payload(args, input, context)));
    panic::set_hook(previous);
    match outcome {
        Ok(result) => result,
        Err(_) => {
            let message = captured
                .lock()
                .ok()
                .and_then(|mut slot| slot.take())
                .unwrap_or_else(|| "panic without a message".to_string());
            Err(PayloadError::new(codes::PANIC, message))
        }
    }
}

fn panic_text(info: &panic::PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    let message = payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic payload".to_string());
    let location = info
        .location()
        .map(|location| format!(" ({}:{})", location.file(), location.line()))
        .unwrap_or_default();
    let mut text: String = message.chars().chain(location.chars()).collect();
    if text.chars().count() > PANIC_MESSAGE_CHARS {
        // Cut on a character boundary: the message may hold arbitrary document text.
        let end = text
            .char_indices()
            .nth(PANIC_MESSAGE_CHARS)
            .map_or(text.len(), |(index, _)| index);
        text.truncate(end);
    }
    text
}

/// Serializes into a bounded buffer. Check the cap as the JSON grows so oversized
/// results never need another result-sized allocation just to be rejected.
fn write_response(
    response: &Response,
    report: isolation::IsolationReport,
    cap: u64,
) -> Result<i32, ChildFailure> {
    let mut body = ResponseBuffer {
        bytes: Vec::new(),
        cap,
        overflow: false,
    };
    if let Err(error) = serde_json::to_writer(&mut body, response) {
        if !body.overflow {
            return Err(ChildFailure::protocol(error.to_string()));
        }
        let error = PayloadError::new(
            codes::OUTPUT_TOO_LARGE,
            "payload result exceeds the output cap",
        );
        body.bytes.clear();
        serde_json::to_writer(&mut body, &Response::failed(error, report))
            .map_err(|error| ChildFailure::protocol(error.to_string()))?;
    }
    write_all(&protocol::frame_header(body.bytes.len()))?;
    write_all(&body.bytes)?;
    Ok(EXIT_OK)
}

/// The serializer writes one chunk at a time and stops on the first overflow.
struct ResponseBuffer {
    bytes: Vec<u8>,
    cap: u64,
    overflow: bool,
}

impl io::Write for ResponseBuffer {
    fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
        let next_len = self.bytes.len().saturating_add(chunk.len());
        if next_len as u64 > self.cap {
            self.overflow = true;
            return Err(io::Error::other("response exceeds its output budget"));
        }
        if next_len > self.bytes.capacity() {
            let cap = self.cap.min(usize::MAX as u64) as usize;
            let capacity = next_len
                .max(self.bytes.capacity().saturating_mul(2))
                .min(cap);
            self.bytes.reserve_exact(capacity - self.bytes.len());
        }
        self.bytes.extend_from_slice(chunk);
        Ok(chunk.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Writes straight to the descriptor in a loop: no Rust stdout buffer is involved, so
/// the frame is complete on the pipe when this returns and nothing depends on flushes
/// at exit.
fn write_all(frame: &[u8]) -> Result<(), ChildFailure> {
    let stdout = io::stdout();
    let mut sent = 0;
    while sent < frame.len() {
        let written = rustix::io::write(&stdout, &frame[sent..]).map_err(|errno| {
            ChildFailure::protocol(format!("stdout write failed: {}", io::Error::from(errno)))
        })?;
        if written == 0 {
            return Err(ChildFailure::protocol("supervisor stopped reading"));
        }
        sent += written;
    }
    Ok(())
}
