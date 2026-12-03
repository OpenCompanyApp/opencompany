//! The resource contract for one sandboxed run.
//!
//! A [`Limits`] value is enforced twice, on purpose. The supervisor refuses work that
//! exceeds a limit before any process exists (input size) and remains the authority for
//! the wall-clock deadline and the output cap. The child applies the same values to itself
//! through `setrlimit` before it reads a single untrusted byte, so a parser that turns
//! hostile cannot outlive its budget even if the supervisor thread is delayed. Both sides
//! validate the value, and a value that cannot confine anything is rejected rather than
//! silently widened.
//!
//! CPU time is enforced with `RLIMIT_CPU`, which counts whole seconds: the limit is rounded
//! up, and the hard limit sits one second above the soft one so that a blocked `SIGXCPU`
//! still ends in `SIGKILL` instead of an unbounded run.

use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

/// Smallest address space that lets a Rust child start, load its allocator arena and keep
/// room for the wall-clock watchdog thread.
pub const MIN_ADDRESS_SPACE_BYTES: u64 = 64 * 1024 * 1024;

/// Smallest output cap that can always carry an error frame.
pub const MIN_OUTPUT_BYTES: u64 = 1024;

/// Smallest descriptor table that leaves room for the three protocol descriptors and a few
/// more that libc may touch while starting up.
pub const MIN_OPEN_FILES: u64 = 8;

/// Upper bound for every limit. Values above it are refused instead of being truncated
/// into a `setrlimit` call.
const MAX_LIMIT: u64 = 1 << 44;

/// Resource limits for one sandboxed run. See the [module](self) documentation for who
/// enforces what.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// `RLIMIT_AS`: ceiling on the child's virtual memory in bytes. Allocation failures
    /// below this ceiling surface as [`super::SandboxError::MemoryLimit`].
    pub max_address_space_bytes: u64,
    /// CPU time the child may consume, in milliseconds. The soft `RLIMIT_CPU` is this value
    /// rounded up to whole seconds.
    pub cpu_time_ms: u64,
    /// Wall-clock budget in milliseconds, measured from the spawn of the child.
    pub wall_time_ms: u64,
    /// Largest input the supervisor will hand to a child. Larger inputs are refused
    /// without spawning.
    pub max_input_bytes: u64,
    /// Largest response frame the child may produce and the supervisor will read.
    pub max_output_bytes: u64,
    /// `RLIMIT_FSIZE`: largest file the child may create or extend, in bytes. `0` forbids
    /// writes of any size.
    pub max_file_size_bytes: u64,
    /// `RLIMIT_NOFILE`: descriptor table size of the child.
    pub max_open_files: u64,
}

impl Default for Limits {
    /// Budgets for one document extraction: a gigabyte of address space for parsers that
    /// expand compressed streams in memory, fifteen seconds of CPU, and an eight-megabyte
    /// text projection.
    fn default() -> Self {
        Self {
            max_address_space_bytes: 1024 * 1024 * 1024,
            cpu_time_ms: 15_000,
            wall_time_ms: 60_000,
            max_input_bytes: 64 * 1024 * 1024,
            max_output_bytes: 8 * 1024 * 1024,
            max_file_size_bytes: 0,
            max_open_files: 16,
        }
    }
}

impl Limits {
    /// Rejects values that could not confine a child. Both the supervisor and the child
    /// call this, so a tampered environment cannot hand the child a zero limit that
    /// `setrlimit` would reinterpret.
    pub fn validate(&self) -> Result<(), InvalidLimits> {
        for (name, value) in [
            ("max_address_space_bytes", self.max_address_space_bytes),
            ("cpu_time_ms", self.cpu_time_ms),
            ("wall_time_ms", self.wall_time_ms),
            ("max_input_bytes", self.max_input_bytes),
            ("max_output_bytes", self.max_output_bytes),
            ("max_file_size_bytes", self.max_file_size_bytes),
            ("max_open_files", self.max_open_files),
        ] {
            if value > MAX_LIMIT {
                return Err(InvalidLimits::too_large(name));
            }
        }
        // The wire prefix is a u32; refuse budgets that cannot fit that prefix.
        for (field, value) in [
            ("max_input_bytes", self.max_input_bytes),
            ("max_output_bytes", self.max_output_bytes),
        ] {
            if value > u64::from(u32::MAX) {
                return Err(InvalidLimits::too_large(field));
            }
        }
        if self.max_address_space_bytes < MIN_ADDRESS_SPACE_BYTES {
            return Err(InvalidLimits::too_small("max_address_space_bytes"));
        }
        if self.cpu_time_ms == 0 {
            return Err(InvalidLimits::too_small("cpu_time_ms"));
        }
        if self.wall_time_ms == 0 {
            return Err(InvalidLimits::too_small("wall_time_ms"));
        }
        if self.max_output_bytes < MIN_OUTPUT_BYTES {
            return Err(InvalidLimits::too_small("max_output_bytes"));
        }
        if self.max_open_files < MIN_OPEN_FILES {
            return Err(InvalidLimits::too_small("max_open_files"));
        }
        Ok(())
    }

    /// The CPU budget as a duration.
    pub fn cpu_time(self) -> Duration {
        Duration::from_millis(self.cpu_time_ms)
    }

    /// The wall-clock budget as a duration.
    pub fn wall_time(self) -> Duration {
        Duration::from_millis(self.wall_time_ms)
    }

    /// The soft `RLIMIT_CPU` in whole seconds. A budget under one second still buys one
    /// second; `RLIMIT_CPU` has no finer unit.
    pub(crate) fn cpu_seconds(self) -> u64 {
        self.cpu_time_ms.div_ceil(1000).max(1)
    }
}

/// A [`Limits`] value that could not confine a child.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[error("invalid sandbox limits: {field} {problem}")]
pub struct InvalidLimits {
    /// The offending field of [`Limits`].
    pub field: &'static str,
    /// Why the value is refused.
    pub problem: &'static str,
}

impl InvalidLimits {
    pub(crate) fn too_small(field: &'static str) -> Self {
        Self {
            field,
            problem: "is below the smallest value that confines a child",
        }
    }

    pub(crate) fn too_large(field: &'static str) -> Self {
        Self {
            field,
            problem: "exceeds the largest value the sandbox accepts",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_validate_and_round_trip_through_json() {
        let limits = Limits::default();
        limits.validate().unwrap();
        let json = serde_json::to_string(&limits).unwrap();
        assert_eq!(serde_json::from_str::<Limits>(&json).unwrap(), limits);
    }

    #[test]
    fn values_that_could_not_confine_a_child_are_rejected() {
        for mutate in [
            |l: &mut Limits| l.max_address_space_bytes = 1024,
            |l: &mut Limits| l.cpu_time_ms = 0,
            |l: &mut Limits| l.wall_time_ms = 0,
            |l: &mut Limits| l.max_output_bytes = 10,
            |l: &mut Limits| l.max_open_files = 1,
            |l: &mut Limits| l.max_input_bytes = u64::MAX,
        ] {
            let mut limits = Limits::default();
            mutate(&mut limits);
            assert!(limits.validate().is_err(), "{limits:?}");
        }
    }

    #[test]
    fn unknown_fields_are_rejected_so_a_stale_field_cannot_silently_disappear() {
        let json = serde_json::to_string(&Limits::default()).unwrap();
        let tampered = json.trim_end_matches('}').to_string() + ",\"extra\":1}";
        assert!(serde_json::from_str::<Limits>(&tampered).is_err());
    }

    #[test]
    fn cpu_budget_rounds_up_to_whole_seconds() {
        let limits = Limits {
            cpu_time_ms: 1,
            ..Limits::default()
        };
        assert_eq!(limits.cpu_seconds(), 1);
        let limits = Limits {
            cpu_time_ms: 15_001,
            ..Limits::default()
        };
        assert_eq!(limits.cpu_seconds(), 16);
    }
}
