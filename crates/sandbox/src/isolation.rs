//! Child-side isolation: the hard limits a child applies to itself before it reads input.
//!
//! [`close_descriptors`] runs first in the freshly executed child, then [`enter`]. Every
//! step fails closed: the child exits with a dedicated code and never touches the input.
//!
//! 0. Shake off inherited descriptors. Rust opens files with `O_CLOEXEC`, but C libraries
//!    (database clients, TLS, FFI) do not, and a leaked socket would let a compromised
//!    parser talk to the database. Safe Rust cannot close a raw descriptor, so when any
//!    is found the child marks it close-on-exec and executes itself once more.
//! 1. Link to the supervisor: on Linux, `PR_SET_PDEATHSIG` makes the kernel send the child
//!    `SIGKILL` when the thread that spawned it exits, so a crashed supervisor cannot leave
//!    a parser running. The signal only covers a parent that dies *after* the call, so the
//!    parent id is checked on both sides of the call.
//! 2. Core dumps off, then `RLIMIT_AS`, `RLIMIT_CPU`, `RLIMIT_FSIZE` and `RLIMIT_NOFILE`,
//!    each with the hard limit lowered to match so the child cannot raise it again. A
//!    request above the parent's own hard limit is clamped: a tighter sandbox is always
//!    acceptable, a looser one never.
//! 3. A wall-clock watchdog thread that aborts the process when the budget runs out. It
//!    exists because the supervisor's deadline cannot help if the supervisor itself is
//!    gone (macOS has no parent-death signal) and because `abort` cannot be deferred by
//!    exit handlers the way `exit` can.
//! 4. The syscall filter (Linux only, see [`crate::seccomp`]). It is installed last
//!    because the earlier steps need syscalls the filter refuses.
//!
//! # Platform gaps
//!
//! On Linux every layer above is enforced by the kernel. On macOS only the `setrlimit`
//! family, the descriptor close and the watchdog exist: there is no parent-death signal,
//! `RLIMIT_AS` is accepted but not enforced by the Darwin kernel, and no syscall filter is
//! installed without a Seatbelt profile, which this crate does not carry. [`IsolationReport`]
//! states exactly which layers a run had, so the application can log or refuse the gap.
//! Development on macOS is the supported use; production runs on Linux.

use crate::limits::Limits;
use rustix::process::{Resource, Rlimit};
use serde::{Deserialize, Serialize};
use std::io;
use std::os::unix::process::CommandExt as _;
use std::time::Duration;
use thiserror::Error;

/// Exit code of a child whose supervisor was not the expected process.
pub const EXIT_PARENT_LINK: i32 = 140;
/// Exit code of a child that could not close its inherited descriptors.
pub const EXIT_DESCRIPTORS: i32 = 141;
/// Exit code of a child that could not disable core dumps.
pub const EXIT_CORE_DUMPS: i32 = 142;
/// Exit code of a child that could not set its address-space limit.
pub const EXIT_ADDRESS_SPACE: i32 = 143;
/// Exit code of a child that could not set its CPU limit.
pub const EXIT_CPU: i32 = 144;
/// Exit code of a child that could not set its file-size limit.
pub const EXIT_FILE_SIZE: i32 = 145;
/// Exit code of a child that could not set its descriptor-table limit.
pub const EXIT_OPEN_FILES: i32 = 146;
/// Exit code of a child that could not start its wall-clock watchdog.
pub const EXIT_WALL_WATCHDOG: i32 = 147;
/// Exit code of a child that could not install its syscall filter.
pub const EXIT_SYSCALL_FILTER: i32 = 148;

/// Exit code of a child that failed the wire protocol (bad limits, unreadable frame).
pub const EXIT_PROTOCOL: i32 = 125;

/// Written to stderr by the watchdog just before it aborts the process. The supervisor
/// matches on it to tell a wall-clock abort from a crash.
pub const WALL_TIMEOUT_MARKER: &str = "oc-sandbox: wall-clock budget exhausted\n";

/// Maps an isolation exit code to the layer that failed. `None` for codes that are not
/// isolation failures.
pub fn layer_for_exit_code(code: i32) -> Option<&'static str> {
    Some(match code {
        EXIT_PARENT_LINK => "parent link",
        EXIT_DESCRIPTORS => "inherited descriptors",
        EXIT_CORE_DUMPS => "core dumps",
        EXIT_ADDRESS_SPACE => "address space limit",
        EXIT_CPU => "CPU limit",
        EXIT_FILE_SIZE => "file size limit",
        EXIT_OPEN_FILES => "open files limit",
        EXIT_WALL_WATCHDOG => "wall-clock watchdog",
        EXIT_SYSCALL_FILTER => "syscall filter",
        _ => return None,
    })
}

/// Which isolation layers a child applied to itself, reported in every response.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsolationReport {
    /// A syscall filter is in force (Linux).
    pub syscall_filter: bool,
    /// Effective, enforced `RLIMIT_AS` in bytes. Absent where the kernel cannot enforce it.
    pub address_space_bytes: Option<u64>,
    /// Soft `RLIMIT_CPU` in whole seconds.
    pub cpu_seconds: Option<u32>,
    /// A watchdog thread aborts the process when the wall-clock budget runs out.
    pub wall_watchdog: bool,
    /// `RLIMIT_CORE` is zero.
    pub core_dumps_disabled: bool,
    /// `RLIMIT_FSIZE` is in force.
    pub file_size_limit: bool,
    /// `RLIMIT_NOFILE` is in force.
    pub open_files_limit: bool,
    /// The kernel kills the child when its supervisor dies (Linux only).
    pub parent_death_signal: bool,
    /// Descriptors other than the protocol pipes that were open at child entry.
    pub descriptors_closed: u32,
}

impl IsolationReport {
    /// Names of the layers this run did not have, for logging and for the operator probe.
    pub fn gaps(&self) -> Vec<&'static str> {
        let mut gaps = Vec::new();
        if !self.syscall_filter {
            gaps.push("syscall_filter");
        }
        if self.address_space_bytes.is_none() {
            gaps.push("address_space_limit");
        }
        if self.cpu_seconds.is_none() {
            gaps.push("cpu_limit");
        }
        if !self.wall_watchdog {
            gaps.push("wall_watchdog");
        }
        if !self.core_dumps_disabled {
            gaps.push("core_dumps_disabled");
        }
        if !self.file_size_limit {
            gaps.push("file_size_limit");
        }
        if !self.open_files_limit {
            gaps.push("open_files_limit");
        }
        if !self.parent_death_signal {
            gaps.push("parent_death_signal");
        }
        gaps
    }
}

/// A layer that could not be applied. The child exits with `exit_code` and prints this
/// error on stderr; the supervisor turns the code back into `layer`.
#[derive(Debug, Error)]
#[error("{layer}: {source}")]
pub struct IsolationFailure {
    /// Human name of the layer, matching [`layer_for_exit_code`].
    pub layer: &'static str,
    /// Exit code the child uses for this layer.
    pub exit_code: i32,
    /// Why the kernel refused.
    #[source]
    pub source: io::Error,
}

impl IsolationFailure {
    fn new(layer: &'static str, exit_code: i32, source: io::Error) -> Self {
        Self {
            layer,
            exit_code,
            source,
        }
    }
}

/// Applies every isolation layer the platform offers. `descriptors_closed` is the count
/// [`close_descriptors`] reported. See the [module](self) documentation for the order and
/// for why each step is before the input is read.
pub fn enter(
    limits: &Limits,
    expected_parent: i32,
    descriptors_closed: u32,
    _threads: bool,
) -> Result<IsolationReport, IsolationFailure> {
    let mut report = IsolationReport {
        descriptors_closed,
        ..IsolationReport::default()
    };
    report.parent_death_signal = link_parent(expected_parent)?;
    set_limit(Resource::Core, 0, 0)
        .map_err(|e| IsolationFailure::new("core dumps", EXIT_CORE_DUMPS, e))?;
    #[cfg(target_os = "linux")]
    {
        // A piped kernel core handler can ignore RLIMIT_CORE. Mark the process
        // non-dumpable before it receives documents, including on such hosts.
        rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable)
            .map_err(|error| {
                IsolationFailure::new("core dumps", EXIT_CORE_DUMPS, io::Error::from(error))
            })?;
    }
    report.core_dumps_disabled = true;
    #[cfg(target_os = "linux")]
    {
        report.address_space_bytes = Some(apply(
            Resource::As,
            limits.max_address_space_bytes,
            "address space limit",
            EXIT_ADDRESS_SPACE,
        )?);
    }
    // The hard limit sits one second above the soft one: a child that blocks SIGXCPU
    // still cannot outlive its budget, while the normal case reports a clean SIGXCPU.
    // Both values are computed before the single `setrlimit` call, because lowering the
    // hard limit first would make the one-second headroom impossible to add afterwards.
    let cpu_hard_ceiling = hard_limit(Resource::Cpu);
    let cpu_soft = limits.cpu_seconds().min(cpu_hard_ceiling);
    let cpu_hard = cpu_soft.saturating_add(1).min(cpu_hard_ceiling);
    set_limit(Resource::Cpu, cpu_soft, cpu_hard)
        .map_err(|e| IsolationFailure::new("CPU limit", EXIT_CPU, e))?;
    report.cpu_seconds = Some(u32::try_from(cpu_soft).unwrap_or(u32::MAX));
    apply(
        Resource::Fsize,
        limits.max_file_size_bytes,
        "file size limit",
        EXIT_FILE_SIZE,
    )?;
    report.file_size_limit = true;
    apply(
        Resource::Nofile,
        limits.max_open_files,
        "open files limit",
        EXIT_OPEN_FILES,
    )?;
    report.open_files_limit = true;
    start_wall_watchdog(limits.wall_time())
        .map_err(|e| IsolationFailure::new("wall-clock watchdog", EXIT_WALL_WATCHDOG, e))?;
    report.wall_watchdog = true;
    // Must be last: every earlier step needs syscalls the filter refuses.
    #[cfg(target_os = "linux")]
    {
        crate::seccomp::install(rustix::process::getpid().as_raw_pid(), _threads)
            .map_err(|e| IsolationFailure::new("syscall filter", EXIT_SYSCALL_FILTER, e))?;
        report.syscall_filter = true;
    }
    Ok(report)
}

/// Ties the child's lifetime to the supervisor. The parent id is checked on both sides of
/// the `PR_SET_PDEATHSIG` call because the signal only covers a parent that dies after it.
fn link_parent(expected_parent: i32) -> Result<bool, IsolationFailure> {
    let gone = || {
        IsolationFailure::new(
            "parent link",
            EXIT_PARENT_LINK,
            io::Error::new(
                io::ErrorKind::NotFound,
                "the process that spawned this child is gone",
            ),
        )
    };
    if current_parent() != expected_parent {
        return Err(gone());
    }
    #[cfg(target_os = "linux")]
    {
        use rustix::process::Signal;
        rustix::process::set_parent_process_death_signal(Some(Signal::KILL)).map_err(|errno| {
            IsolationFailure::new("parent link", EXIT_PARENT_LINK, io::Error::from(errno))
        })?;
        if current_parent() != expected_parent {
            return Err(gone());
        }
        Ok(true)
    }
    #[cfg(not(target_os = "linux"))]
    {
        // No parent-death signal on this platform: the supervisor's kill and the in-child
        // watchdog are the remaining bounds. Reported as a gap.
        Ok(false)
    }
}

/// The parent's process id; zero when the kernel reports none.
fn current_parent() -> i32 {
    rustix::process::Pid::as_raw(rustix::process::getppid())
}

/// Shakes off every descriptor above the protocol pipes and returns how many there were.
///
/// Safe Rust has no way to close a raw descriptor: closing one that some owned handle
/// still points at is undefined behaviour, which is why `close_fds` marks its closing
/// functions `unsafe`. Its safe half is enough here, at the price of one more `exec`:
/// the child marks every descriptor from 3 up as close-on-exec and executes itself again
/// with the same arguments, the same environment plus a marker. The new image inherits
/// only the three protocol pipes and reports the count for us. This runs before anything
/// else, while the child is single-threaded, so nothing can open a descriptor during
/// the scan. On the common path there is nothing to close and no second exec happens.
pub fn close_descriptors() -> Result<u32, IsolationFailure> {
    let failed =
        |error: io::Error| IsolationFailure::new("inherited descriptors", EXIT_DESCRIPTORS, error);
    let count = close_fds::iter_open_fds(3).count();
    if let Ok(previous_count) = std::env::var(crate::child::DESCRIPTORS_CLOSED_ENV) {
        if count != 0 {
            return Err(failed(io::Error::other(
                "descriptors survived close-on-exec",
            )));
        }
        return previous_count
            .parse()
            .map_err(|_| failed(io::Error::other("corrupt descriptor marker")));
    }
    if count == 0 {
        return Ok(0);
    }
    close_fds::set_fds_cloexec(3, &[]);
    let mut command = std::process::Command::new(std::env::current_exe().map_err(failed)?);
    command.args(std::env::args_os().skip(1));
    for (key, value) in std::env::vars_os() {
        command.env(key, value);
    }
    command.env(
        crate::child::DESCRIPTORS_CLOSED_ENV,
        u32::try_from(count).unwrap_or(u32::MAX).to_string(),
    );
    command
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit());
    // `exec` replaces the process and returns only when that failed.
    Err(failed(command.exec()))
}

fn set_limit(resource: Resource, soft: u64, hard: u64) -> io::Result<()> {
    rustix::process::setrlimit(
        resource,
        Rlimit {
            current: Some(soft),
            maximum: Some(hard),
        },
    )
    .map_err(io::Error::from)
}

/// Sets one limit with the hard bound pinned to the same value, so the child can never
/// raise it again. A request above the parent's own hard limit is clamped to it: a
/// tighter sandbox is always acceptable, a looser one never. Returns the effective value.
fn apply(
    resource: Resource,
    requested: u64,
    layer: &'static str,
    exit_code: i32,
) -> Result<u64, IsolationFailure> {
    let failed = |e: io::Error| IsolationFailure::new(layer, exit_code, e);
    let effective = requested.min(hard_limit(resource));
    set_limit(resource, effective, effective).map_err(failed)?;
    Ok(effective)
}

/// The parent's hard limit for `resource`; `u64::MAX` when it is unlimited. `getrlimit`
/// returns the raw kernel values and cannot fail.
fn hard_limit(resource: Resource) -> u64 {
    rustix::process::getrlimit(resource)
        .maximum
        .unwrap_or(u64::MAX)
}

/// The watchdog sleeps for the whole budget and then aborts. `abort` is used on purpose:
/// unlike `exit` it runs no exit handlers, so a compromised parser cannot park a
/// never-returning handler to hold the process open past its deadline.
///
/// The function returns only once the thread has started and is about to sleep. A new
/// thread finishes some of its own start-up bookkeeping after `spawn` returns, and
/// that must not race the syscall filter installed right after this.
fn start_wall_watchdog(wall: Duration) -> io::Result<()> {
    let (ready, started) = std::sync::mpsc::channel::<()>();
    std::thread::Builder::new()
        .name("oc-sandbox-wall".into())
        .stack_size(128 * 1024)
        .spawn(move || {
            let _ = ready.send(());
            std::thread::sleep(wall);
            // The marker lets the supervisor classify the abort; a failed write (closed
            // stderr) must not stop the abort.
            let _ = rustix::io::write(io::stderr(), WALL_TIMEOUT_MARKER.as_bytes());
            std::process::abort();
        })?;
    // The handle is dropped on purpose: the thread is detached and ends the process.
    started
        .recv()
        .map_err(|_| io::Error::other("the watchdog thread ended before it started"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_map_to_layers_and_nothing_else() {
        for code in [
            EXIT_PARENT_LINK,
            EXIT_DESCRIPTORS,
            EXIT_CORE_DUMPS,
            EXIT_ADDRESS_SPACE,
            EXIT_CPU,
            EXIT_FILE_SIZE,
            EXIT_OPEN_FILES,
            EXIT_WALL_WATCHDOG,
            EXIT_SYSCALL_FILTER,
        ] {
            assert!(layer_for_exit_code(code).is_some(), "{code}");
        }
        for code in [0, 1, 101, 124, EXIT_PROTOCOL, 149, 150] {
            assert_eq!(layer_for_exit_code(code), None, "{code}");
        }
    }

    // An empty report names every layer as missing; a full Linux report names none.
    #[test]
    fn report_lists_missing_layers() {
        assert_eq!(
            IsolationReport::default().gaps(),
            vec![
                "syscall_filter",
                "address_space_limit",
                "cpu_limit",
                "wall_watchdog",
                "core_dumps_disabled",
                "file_size_limit",
                "open_files_limit",
                "parent_death_signal",
            ]
        );
        let full = IsolationReport {
            syscall_filter: true,
            address_space_bytes: Some(1),
            cpu_seconds: Some(1),
            wall_watchdog: true,
            core_dumps_disabled: true,
            file_size_limit: true,
            open_files_limit: true,
            parent_death_signal: true,
            descriptors_closed: 0,
        };
        assert!(full.gaps().is_empty());
    }

    #[test]
    fn failure_carries_layer_code_and_cause() {
        let failure = IsolationFailure::new("CPU limit", EXIT_CPU, io::Error::other("nope"));
        assert_eq!(failure.to_string(), "CPU limit: nope");
        assert_eq!(layer_for_exit_code(failure.exit_code), Some(failure.layer));
        assert_eq!(failure.exit_code, EXIT_CPU);
    }
}
