//! Typed failures of a sandboxed run.
//!
//! Every way a run can go wrong is a variant here. A child that crashes, hangs, blows
//! its memory or CPU budget, writes too much, or never answers is a value, never a panic
//! and never an untyped `io::Error`, so the caller can map each case to its own policy
//! (retry with a larger budget, report a corrupt file, send a scan to OCR).

use crate::payload::PayloadError;
use std::io;
use thiserror::Error;

/// Bytes of the child's stderr kept for diagnosis. Enough for a panic message or the
/// allocation-failure line, small enough that a flooding payload cannot grow the parent.
pub const STDERR_TAIL_BYTES: usize = 16 * 1024;

/// Why a sandboxed run failed.
#[derive(Debug, Error)]
pub enum SandboxError {
    /// The worker binary could not be executed.
    #[error("sandbox worker could not be started: {source}")]
    Spawn {
        /// The operating system error.
        #[source]
        source: io::Error,
    },
    /// Limits, payload name or arguments were refused before anything ran.
    #[error("invalid sandbox {what}: {reason}")]
    Invalid {
        /// What was refused.
        what: &'static str,
        /// Why.
        reason: String,
    },
    /// The input exceeds `Limits::max_input_bytes`; nothing was spawned.
    #[error("input of {size} bytes exceeds the sandbox input limit of {limit} bytes")]
    InputTooLarge {
        /// Size of the input in bytes.
        size: usize,
        /// The limit in bytes.
        limit: u64,
    },
    /// The child used up its wall-clock budget and was killed.
    #[error("sandbox child used up its {ms} ms wall-clock budget and was killed")]
    WallTimeout {
        /// The budget in milliseconds.
        ms: u64,
    },
    /// The child used up its CPU budget.
    #[error("sandbox child used up its CPU budget and was killed by SIGXCPU")]
    CpuLimit,
    /// The child could not allocate within its address-space limit.
    #[error("sandbox child exhausted its address-space limit and aborted")]
    MemoryLimit,
    /// The child produced a response larger than `Limits::max_output_bytes`.
    #[error("sandbox child produced more than its {limit}-byte output cap")]
    OutputTooLarge {
        /// The cap in bytes.
        limit: u64,
    },
    /// The payload ran and reported a failure of its own.
    #[error("sandbox payload {0}")]
    Payload(#[from] PayloadError),
    /// The child died from a signal: a bug in a parser, a stack overflow, an abort that
    /// was not an allocation failure, or an external `SIGKILL`. The stderr tail is the
    /// `source` of this error, so it reaches logs through the error chain but never the
    /// agent-facing message.
    #[error("sandbox child killed by signal {signal}")]
    Crashed {
        /// The signal number.
        signal: i32,
        /// Tail of the child's stderr, for logs only.
        #[source]
        stderr_tail: StderrTail,
    },
    /// The worker exited without writing a response. Usually a binary that does not
    /// implement the child entry (`opencompany_sandbox::is_child_invocation`).
    #[error("sandbox worker exited without a response (code {code:?}, signal {signal:?})")]
    WorkerExited {
        /// Exit code, when the worker exited normally.
        code: Option<i32>,
        /// Signal, when the worker died from one.
        signal: Option<i32>,
        /// Tail of the worker's stderr, for logs only.
        #[source]
        stderr_tail: StderrTail,
    },
    /// The child could not apply one of its isolation layers and never read the input.
    #[error("sandbox child could not apply its {layer}")]
    Isolation {
        /// The layer, matching `isolation::layer_for_exit_code`.
        layer: &'static str,
        /// The cause the child printed, for logs only.
        #[source]
        stderr_tail: StderrTail,
    },
    /// The worker does not speak the wire protocol.
    #[error("sandbox protocol failure: {detail}")]
    Protocol {
        /// What was wrong with the stream.
        detail: String,
    },
    /// A pipe to the child failed.
    #[error("sandbox I/O failure: {source}")]
    Io {
        /// The operating system error.
        #[source]
        source: io::Error,
    },
}

impl SandboxError {
    pub(crate) fn invalid(what: &'static str, reason: impl Into<String>) -> Self {
        Self::Invalid {
            what,
            reason: reason.into(),
        }
    }

    /// Whether the request exceeded an input, output, memory, wall or CPU
    /// limit. A retry only makes sense with a
    /// larger limit; everything else needs a different fix.
    pub fn is_budget(&self) -> bool {
        matches!(
            self,
            Self::WallTimeout { .. }
                | Self::CpuLimit
                | Self::MemoryLimit
                | Self::OutputTooLarge { .. }
                | Self::InputTooLarge { .. }
        )
    }

    /// Whether the sandbox itself was unable to confine the child on this host, as
    /// opposed to the document being at fault.
    pub fn is_isolation_failure(&self) -> bool {
        matches!(self, Self::Isolation { .. } | Self::Spawn { .. })
    }
}

/// The last bytes a child wrote to stderr, lossily decoded. Kept out of `Display` so
/// document fragments a parser printed never reach an agent; logs get it through
/// `Debug` or `as_str`.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct StderrTail(String);

impl StderrTail {
    pub(crate) fn new(bytes: &[u8]) -> Self {
        Self(String::from_utf8_lossy(bytes).trim().to_string())
    }

    /// The captured text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The captured text, consuming the tail.
    pub fn into_string(self) -> String {
        self.0
    }
}

impl From<io::Error> for SandboxError {
    fn from(source: io::Error) -> Self {
        Self::Io { source }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_failures_are_told_apart_from_document_failures() {
        for error in [
            SandboxError::WallTimeout { ms: 1 },
            SandboxError::CpuLimit,
            SandboxError::MemoryLimit,
            SandboxError::OutputTooLarge { limit: 1 },
        ] {
            assert!(error.is_budget(), "{error}");
            assert!(!error.is_isolation_failure());
        }
        let error = SandboxError::Isolation {
            layer: "syscall filter",
            stderr_tail: StderrTail::new(b"EPERM"),
        };
        assert!(error.is_isolation_failure());
        assert!(!error.is_budget());
    }

    // A parser that printed document text must not leak it through Display.
    #[test]
    fn stderr_tail_stays_out_of_display_messages() {
        let error = SandboxError::Crashed {
            signal: 6,
            stderr_tail: StderrTail::new(b"  secret paragraph \xff\n"),
        };
        let shown = error.to_string();
        assert!(shown.contains("signal 6"), "{shown}");
        assert!(!shown.contains("secret"), "{shown}");
        assert_eq!(error.stderr_tail().as_str(), "secret paragraph \u{fffd}");
    }

    impl SandboxError {
        fn stderr_tail(&self) -> &StderrTail {
            match self {
                Self::Crashed { stderr_tail, .. }
                | Self::WorkerExited { stderr_tail, .. }
                | Self::Isolation { stderr_tail, .. } => stderr_tail,
                _ => panic!("variant without a stderr tail"),
            }
        }
    }
}
