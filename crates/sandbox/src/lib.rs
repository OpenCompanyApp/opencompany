//! # opencompany-sandbox
//!
//! Runs untrusted parsing in a disposable child process with bounded resources.
//!
//! OpenCompany parses documents its users upload: PDFs, Office files, images. Every one
//! of them is attacker-controlled input to a parser written in C or in Rust with
//! `unsafe` inside its dependencies. The server binary can dispatch that work to a separate process: the host re-executes itself (or a helper binary) with a hidden subcommand,
//! the child applies hard operating-system limits to itself before it reads a byte, and
//! the two talk over stdin and stdout with length-prefixed frames. A crash, a hang, an
//! allocation bomb or a decompression bomb comes back as a typed error; the server
//! process receives the outcome through the supervisor API.
//!
//! ```no_run
//! use opencompany_sandbox::{
//!     ChildContext, PayloadError, Registry, Sandbox, Worker, is_child_invocation, run_child,
//! };
//! use serde_json::{Value, json};
//!
//! fn parse(_args: &Value, input: &[u8], _context: &ChildContext) -> Result<Value, PayloadError> {
//!     // A real payload parses `input` with whatever library it needs; none of that
//!     // code can reach the file system, the network or other processes.
//!     Ok(json!(format!("{} bytes parsed", input.len())))
//! }
//!
//! # fn main() {
//! // 1. The host routes the hidden subcommand to the child entry, first thing in main.
//! let registry = Registry::new().register("demo", parse).clone();
//! if is_child_invocation() {
//!     run_child(&registry);
//! }
//!
//! // 2. The server side builds a sandbox over the same registry.
//! let sandbox = Sandbox::new(Worker::CurrentExe).with_payload("demo", parse);
//! let limits = opencompany_sandbox::Limits::default();
//! let text: String = sandbox
//!     .run("demo", &json!({ "option": true }), b"untrusted bytes", &limits)
//!     .unwrap();
//! assert_eq!(text, "15 bytes parsed");
//! # }
//! ```
//!
//! ## What the child cannot do (Linux)
//!
//! | Layer | Mechanism | Failure it causes |
//! |---|---|---|
//! | Memory | `RLIMIT_AS`, hard limit lowered to match | [`SandboxError::MemoryLimit`] |
//! | CPU | `RLIMIT_CPU`, whole seconds, rounded up | [`SandboxError::CpuLimit`] |
//! | Wall clock | supervisor deadline (`SIGKILL`) and an in-child watchdog | [`SandboxError::WallTimeout`] |
//! | Output | frame cap on both sides of the pipe | [`SandboxError::OutputTooLarge`] |
//! | Crash | a separate process; `catch_unwind` turns panics into payload errors | [`SandboxError::Crashed`], [`SandboxError::Payload`] |
//! | Files, network, exec, ptrace, other processes | seccomp allowlist (module `seccomp`), default `EPERM` | the payload sees `PermissionDenied` |
//! | Leaked descriptors | closed before any limit is applied, through one more `exec` when any leaked | counted in [`IsolationReport::descriptors_closed`] |
//! | Supervisor death | `PR_SET_PDEATHSIG` | the child is killed by the kernel |
//!
//! Nothing in the child is trusted: limits are validated on both sides, the supervisor
//! reads a frame's declared length before its body, and it never buffers more than the
//! output cap.
//!
//! ## Platform gaps
//!
//! Linux enforces every layer. macOS has the `setrlimit` family, the descriptor close
//! and the watchdog, but no parent-death signal, no enforced `RLIMIT_AS` and no syscall
//! filter (that needs a Seatbelt profile this crate does not carry). Every response
//! carries an [`IsolationReport`] saying exactly which layers were in force; call
//! [`Sandbox::probe`] at startup and log or refuse the gaps. Other operating systems do
//! not compile.
//!
//! ## What this crate does not do
//!
//! It does not decide which limits a document gets, cache results, or know anything
//! about documents. A consumer such as `opencompany-extract` registers a payload and
//! maps [`PayloadError`] into its own error type.

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
compile_error!(
    "opencompany-sandbox supports Unix only: Linux in production, macOS for development"
);

mod child;
mod error;
mod isolation;
mod limits;
mod payload;
pub mod protocol;
#[cfg(target_os = "linux")]
mod seccomp;
pub mod selftest;
mod supervisor;

pub use child::{
    CHILD_SUBCOMMAND, DESCRIPTORS_CLOSED_ENV, LIMITS_ENV, PARENT_PID_ENV, is_child_invocation,
    run_child,
};
pub use error::{STDERR_TAIL_BYTES, SandboxError, StderrTail};
pub use isolation::{
    EXIT_ADDRESS_SPACE, EXIT_CORE_DUMPS, EXIT_CPU, EXIT_DESCRIPTORS, EXIT_FILE_SIZE,
    EXIT_OPEN_FILES, EXIT_PARENT_LINK, EXIT_PROTOCOL, EXIT_SYSCALL_FILTER, EXIT_WALL_WATCHDOG,
    IsolationReport, WALL_TIMEOUT_MARKER,
};
pub use limits::{
    InvalidLimits, Limits, MIN_ADDRESS_SPACE_BYTES, MIN_OPEN_FILES, MIN_OUTPUT_BYTES,
};
pub use payload::{ChildContext, PROBE_PAYLOAD, PayloadError, PayloadFn, Registry};
pub use supervisor::{Sandbox, Worker};
