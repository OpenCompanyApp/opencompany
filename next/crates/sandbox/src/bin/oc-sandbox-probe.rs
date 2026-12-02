//! `oc-sandbox-probe`: tells an operator whether this host confines sandboxed children.
//!
//! It runs the built-in probe and the confinement selftest against *this binary* in its
//! child role, prints one line per layer, and exits `0` when the platform provides every
//! layer it should, `1` when a layer is missing and `2` when the sandbox itself failed.
//! Run it in a container image or on a developer machine before trusting extraction
//! there: a seccomp-restricted container or a hardened kernel policy shows up here as
//! `syscall_filter` missing or as an isolation failure.
//!
//! ```text
//! $ oc-sandbox-probe
//! syscall_filter        ok
//! address_space_limit   ok (1073741824 bytes)
//! cpu_limit             ok (15 s)
//! ...
//! RESULT: ok
//! ```

use opencompany_sandbox::{IsolationReport, Limits, Registry, Sandbox, Worker, selftest};
use serde_json::Value;
use std::error::Error as _;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut registry = Registry::new();
    selftest::register(&mut registry);
    // The probe is also the child it spawns.
    if opencompany_sandbox::is_child_invocation() {
        opencompany_sandbox::run_child(&registry);
    }
    match check(&registry) {
        Ok(healthy) if healthy => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("sandbox probe failed: {error}");
            let mut source = error.source();
            while let Some(cause) = source {
                eprintln!("  caused by: {cause}");
                source = cause.source();
            }
            ExitCode::from(2)
        }
    }
}

/// Prints the report and the confinement outcomes. `Err` when the sandbox could not run
/// at all; `Ok(false)` when a layer this platform should provide is missing.
fn check(registry: &Registry) -> Result<bool, opencompany_sandbox::SandboxError> {
    let limits = Limits::default();
    let mut sandbox = Sandbox::new(Worker::CurrentExe);
    *sandbox.registry_mut() = registry.clone();

    let report = sandbox.probe(&limits)?;
    print_report(&report);

    let outcomes = sandbox.run::<Value>(selftest::CONFINE, &Value::Null, &[], &limits)?;
    let confined = print_confinement(&outcomes);

    // On macOS the missing syscall filter and parent-death signal are the documented
    // platform gap, not a fault of this host.
    let linux = cfg!(target_os = "linux");
    let unexpected = report
        .gaps()
        .iter()
        .filter(|gap| linux || !matches!(**gap, "syscall_filter" | "parent_death_signal"))
        .count();
    let healthy = unexpected == 0 && (!linux || confined);
    eprintln!(
        "RESULT: {}",
        if healthy {
            "ok"
        } else {
            "this host does not fully confine sandboxed children"
        }
    );
    Ok(healthy)
}

fn print_report(report: &IsolationReport) {
    let line = |layer: &str, state: String| println!("{layer:<22}{state}");
    line("syscall_filter", ok(report.syscall_filter).into());
    line(
        "address_space_limit",
        match report.address_space_bytes {
            Some(bytes) => format!("ok ({bytes} bytes)"),
            None => "missing".into(),
        },
    );
    line(
        "cpu_limit",
        match report.cpu_seconds {
            Some(seconds) => format!("ok ({seconds} s)"),
            None => "missing".into(),
        },
    );
    line("wall_watchdog", ok(report.wall_watchdog).into());
    line("core_dumps_disabled", ok(report.core_dumps_disabled).into());
    line("file_size_limit", ok(report.file_size_limit).into());
    line("open_files_limit", ok(report.open_files_limit).into());
    line("parent_death_signal", ok(report.parent_death_signal).into());
    line("descriptors_closed", report.descriptors_closed.to_string());
}

fn ok(applied: bool) -> &'static str {
    if applied { "ok" } else { "missing" }
}

/// Prints each attempt and returns whether every one that ran was refused.
fn print_confinement(outcomes: &Value) -> bool {
    let Some(object) = outcomes.as_object() else {
        return false;
    };
    let mut all_refused = true;
    for (attempt, outcome) in object {
        // Each outcome is the name of an `io::ErrorKind`, or `allowed` / `skipped`.
        let outcome = outcome.as_str().unwrap_or("unknown");
        println!("{attempt:<22}{outcome}");
        all_refused &= matches!(outcome, "PermissionDenied" | "skipped");
    }
    all_refused
}
