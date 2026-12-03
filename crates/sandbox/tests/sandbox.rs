//! End-to-end tests of the sandbox against the real `oc-sandbox-probe` binary.
//!
//! Every test here spawns a process that goes through the real child entry: real
//! `setrlimit` calls, the real seccomp filter, the real pipes. They are the proof for
//! the limits the crate promises, so each one asserts the typed error (or the clean
//! result) and, where it matters, that the supervisor did not wait longer than the
//! budget allows.

use opencompany_sandbox::protocol::{encode_frame, encode_json_frame};
use opencompany_sandbox::{
    CHILD_SUBCOMMAND, LIMITS_ENV, Limits, PARENT_PID_ENV, Sandbox, SandboxError,
    WALL_TIMEOUT_MARKER, Worker, selftest,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const PROBE: &str = env!("CARGO_BIN_EXE_oc-sandbox-probe");

const SECOND: Duration = Duration::from_secs(1);

fn sandbox() -> Sandbox {
    let mut sandbox = Sandbox::new(Worker::Binary(PROBE.into()));
    selftest::register(sandbox.registry_mut());
    sandbox
}

fn limits() -> Limits {
    Limits {
        wall_time_ms: 20_000,
        ..Limits::default()
    }
}

/// A deterministic pseudo-random input, so length and first/last bytes are checkable.
fn pattern(len: usize) -> Vec<u8> {
    let mut state = 0x1234_5678_9abc_def0_u64;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            (state >> 33) as u8
        })
        .collect()
}

#[derive(Deserialize, Debug, PartialEq)]
struct EchoSummary {
    input_len: usize,
    first: Option<u8>,
    last: Option<u8>,
}

#[test]
fn clean_success_path_round_trips_arguments_and_input() {
    let sandbox = sandbox();
    let input = pattern(3 * 1024 * 1024 + 7);
    let args = json!({
        "text": "héllo \"quoted\" \\ backslash\nnewline",
        "integers": [0_i64, -9_007_199_254_740_993_i64, 18_446_740_737_095_516_150_u64],
        "float": std::f64::consts::PI,
        "nested": { "list": [true, false, null], "deep": { "deeper": [1, 2, 3] } },
    });
    let echo: EchoSummary = sandbox
        .run(selftest::ECHO, &args, &input, &limits())
        .expect("echo succeeds");
    assert_eq!(
        echo,
        EchoSummary {
            input_len: input.len(),
            first: Some(input[0]),
            last: Some(input[input.len() - 1]),
        }
    );
    // Arguments survive JSON on both sides, including numbers beyond f64 precision.
    let echo: Value = sandbox.run(selftest::ECHO, &args, &[], &limits()).unwrap();
    assert_eq!(echo["args"], args);
}

#[test]
fn probe_reports_every_layer_linux_provides() {
    let report = sandbox().probe(&limits()).expect("probe runs");
    assert!(report.wall_watchdog && report.core_dumps_disabled);
    assert!(report.file_size_limit && report.open_files_limit);
    assert_eq!(report.cpu_seconds, Some(15));
    if cfg!(target_os = "linux") {
        assert!(report.gaps().is_empty(), "{report:?}");
        assert_eq!(report.address_space_bytes, Some(1024 * 1024 * 1024));
    }
}

#[test]
fn limits_passed_to_the_child_are_the_effective_ones() {
    let limits = Limits {
        max_address_space_bytes: 128 * 1024 * 1024,
        cpu_time_ms: 2_500,
        ..limits()
    };
    let report = sandbox().probe(&limits).unwrap();
    assert_eq!(
        report.address_space_bytes,
        cfg!(target_os = "linux").then_some(128 * 1024 * 1024)
    );
    // Whole seconds, rounded up.
    assert_eq!(report.cpu_seconds, Some(3));
}

// An allocation above the address-space limit aborts through Rust's allocation failure
// path; the supervisor must name it instead of reporting a generic crash.
#[cfg(target_os = "linux")]
#[test]
fn allocation_bomb_is_a_memory_limit_error() {
    let limits = Limits {
        max_address_space_bytes: 64 * 1024 * 1024,
        ..limits()
    };
    let started = Instant::now();
    let error = sandbox()
        .run::<Value>(
            selftest::ALLOC_BOMB,
            &json!({ "bytes": 512 << 20 }),
            &[],
            &limits,
        )
        .unwrap_err();
    assert!(matches!(error, SandboxError::MemoryLimit), "{error:?}");
    assert!(error.is_budget());
    assert!(started.elapsed() < SECOND, "abort is immediate");
}

// A budget under one whole second still confines: RLIMIT_CPU has no finer unit, so the
// loop is killed at the first second boundary.
#[test]
fn cpu_loop_is_a_cpu_limit_error() {
    let limits = Limits {
        cpu_time_ms: 1_000,
        ..limits()
    };
    let started = Instant::now();
    let error = sandbox()
        .run::<Value>(selftest::CPU_LOOP, &Value::Null, &[], &limits)
        .unwrap_err();
    assert!(matches!(error, SandboxError::CpuLimit), "{error:?}");
    let elapsed = started.elapsed();
    // RLIMIT_CPU is checked on scheduler ticks, so the kill can land a little before
    // the full second of wall time; it must never land far before it.
    assert!(
        elapsed >= SECOND - Duration::from_millis(100),
        "killed no earlier than the budget: {elapsed:?}"
    );
    assert!(elapsed < 6 * SECOND, "killed promptly: {elapsed:?}");
}

// A child that waits rather than computes never reaches its CPU limit; the wall-clock
// deadline has to cut it.
#[test]
fn wall_clock_deadline_kills_a_waiting_child() {
    let limits = Limits {
        wall_time_ms: 300,
        cpu_time_ms: 20_000,
        ..limits()
    };
    let started = Instant::now();
    let error = sandbox()
        .run::<Value>(selftest::SLEEP, &json!({ "ms": 30_000 }), &[], &limits)
        .unwrap_err();
    assert!(
        matches!(error, SandboxError::WallTimeout { ms: 300 }),
        "{error:?}"
    );
    assert!(started.elapsed() < 5 * SECOND, "not the 30 s sleep");
}

// The child refuses to serialize a result above the cap and tells the supervisor why;
// the supervisor promotes that to the limit error it owns.
#[test]
fn oversized_output_is_refused() {
    let limits = Limits {
        max_output_bytes: 64 * 1024,
        ..limits()
    };
    let error = sandbox()
        .run::<Value>(
            selftest::OUTPUT_FLOOD,
            &json!({ "bytes": 2 << 20 }),
            &[],
            &limits,
        )
        .unwrap_err();
    assert!(
        matches!(error, SandboxError::OutputTooLarge { limit: 65_536 }),
        "{error:?}"
    );
    // Just under the cap the same payload succeeds.
    let ok: Value = sandbox()
        .run(
            selftest::OUTPUT_FLOOD,
            &json!({ "bytes": 32_000 }),
            &[],
            &limits,
        )
        .unwrap();
    assert_eq!(ok.as_str().map(str::len), Some(32_000));
}

// The child checks its own output, but a compromised child could write a frame of any
// length straight to the pipe. The supervisor must refuse it by its length alone and
// never buffer more than the cap to find out.
#[test]
fn a_frame_longer_than_the_cap_is_refused_by_the_supervisor() {
    let limits = Limits {
        max_output_bytes: 64 * 1024,
        ..limits()
    };
    let error = sandbox()
        .run::<Value>(
            selftest::STDOUT_RAW_FRAME,
            &json!({ "bytes": 100 * 1024 }),
            &[],
            &limits,
        )
        .unwrap_err();
    assert!(
        matches!(error, SandboxError::OutputTooLarge { limit: 65_536 }),
        "{error:?}"
    );
}

// A payload that prints to stdout corrupts the frame stream: the text is read as a
// length and refused by the cap. The supervisor must neither hang nor read without
// bound. Reject the declared length immediately, without waiting for the frame body.
#[test]
fn stdout_noise_with_an_oversized_prefix_is_refused() {
    let limits = Limits {
        max_output_bytes: 64 * 1024,
        ..limits()
    };
    let started = Instant::now();
    let error = sandbox()
        .run::<Value>(selftest::STDOUT_NOISE, &Value::Null, &[], &limits)
        .unwrap_err();
    assert!(
        matches!(error, SandboxError::OutputTooLarge { limit: 65_536 }),
        "{error:?}"
    );
    assert!(started.elapsed() < 5 * SECOND);
}

#[test]
fn abort_is_a_typed_crash() {
    let error = sandbox()
        .run::<Value>(selftest::ABORT, &Value::Null, &[], &limits())
        .unwrap_err();
    let SandboxError::Crashed { signal, .. } = &error else {
        panic!("expected a crash, got {error:?}");
    };
    assert_eq!(*signal, 6, "SIGABRT");
    assert!(!error.is_budget());
}

// A panicking parser reports its panic text and location as a payload error instead of
// an unexplained exit code 101.
#[test]
fn panic_comes_back_as_a_payload_error_with_its_message() {
    let error = sandbox()
        .run::<Value>(
            selftest::PANIC,
            &json!({ "message": "index past the end of the xref table" }),
            &[],
            &limits(),
        )
        .unwrap_err();
    let SandboxError::Payload(payload) = error else {
        panic!("expected a payload error, got {error:?}");
    };
    assert_eq!(payload.code, "panic");
    assert!(
        payload
            .message
            .contains("index past the end of the xref table"),
        "{}",
        payload.message
    );
    assert!(
        payload.message.contains("selftest.rs"),
        "{}",
        payload.message
    );
}

// stderr is a pipe nobody would drain if the supervisor only waited for stdout; a
// flooding payload must not deadlock it.
#[test]
fn stderr_flood_does_not_deadlock_the_supervisor() {
    let started = Instant::now();
    let result: Value = sandbox()
        .run(
            selftest::STDERR_FLOOD,
            &json!({ "bytes": 2 << 20 }),
            &[],
            &limits(),
        )
        .unwrap();
    assert_eq!(result["written"], json!(2 << 20));
    assert!(started.elapsed() < 5 * SECOND);
}

#[cfg(target_os = "linux")]
#[test]
fn confined_child_cannot_touch_files_network_or_processes() {
    let outcomes: Value = sandbox()
        .run(selftest::CONFINE, &Value::Null, &[], &limits())
        .unwrap();
    let object = outcomes.as_object().expect("object of outcomes");
    // JSON map iteration depends on the workspace's serde_json features.
    let mut names: Vec<&str> = object.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "connect",
            "exec",
            "open_root",
            "read_file",
            "spawn_thread",
            "write_file"
        ]
    );
    for (attempt, outcome) in object {
        assert_eq!(outcome, "PermissionDenied", "{attempt} was not refused");
    }
}

// Threaded renderers still run under the same file, network and process fence.
#[cfg(target_os = "linux")]
#[test]
fn threaded_child_can_start_only_threads() {
    let outcomes: Value = sandbox()
        .run(selftest::CONFINE_THREADED, &Value::Null, &[], &limits())
        .unwrap();
    assert_eq!(outcomes["spawn_thread"], "allowed");
    for attempt in ["open_root", "read_file", "write_file", "connect", "exec"] {
        assert_eq!(outcomes[attempt], "PermissionDenied", "{attempt}");
    }
}

// Rust opens everything with CLOEXEC, so the leak has to be manufactured the way a C
// library would create it: a descriptor above the protocol pipes without the flag.
#[test]
fn inherited_descriptors_are_closed_in_the_child() {
    let file = std::fs::File::open(PROBE).unwrap();
    let flags = rustix::io::fcntl_getfd(&file).unwrap();
    rustix::io::fcntl_setfd(&file, rustix::io::FdFlags::empty()).unwrap();
    let report = sandbox().probe(&limits());
    // Put the flag back so later spawns in this test process do not inherit the file.
    rustix::io::fcntl_setfd(&file, flags).unwrap();
    let report = report.unwrap();
    assert!(report.descriptors_closed >= 1, "{report:?}");
}

#[test]
fn input_over_the_cap_is_refused_without_spawning() {
    // A worker path that cannot run tells the two cases apart: over the cap nothing
    // is spawned, at the cap a spawn is attempted.
    let mut sandbox = Sandbox::new(Worker::Binary("/nonexistent/worker".into()));
    selftest::register(sandbox.registry_mut());
    let limits = Limits {
        max_input_bytes: 16,
        ..limits()
    };
    let error = sandbox
        .run::<Value>(selftest::ECHO, &Value::Null, &[0; 17], &limits)
        .unwrap_err();
    assert!(
        matches!(
            error,
            SandboxError::InputTooLarge {
                size: 17,
                limit: 16
            }
        ),
        "{error:?}"
    );
    let error = sandbox
        .run::<Value>(selftest::ECHO, &Value::Null, &[0; 16], &limits)
        .unwrap_err();
    assert!(matches!(error, SandboxError::Spawn { .. }), "{error:?}");
}

#[test]
fn unknown_payload_and_invalid_limits_are_refused_before_spawning() {
    let sandbox = Sandbox::new(Worker::Binary("/nonexistent/worker".into()));
    let error = sandbox
        .run::<Value>("no.such.payload", &Value::Null, &[], &limits())
        .unwrap_err();
    assert!(
        matches!(
            &error,
            SandboxError::Invalid {
                what: "payload name",
                ..
            }
        ),
        "{error:?}"
    );
    let error = sandbox
        .run::<Value>(
            selftest::ECHO,
            &Value::Null,
            &[],
            &Limits {
                max_address_space_bytes: 1024,
                ..limits()
            },
        )
        .unwrap_err();
    assert!(
        matches!(&error, SandboxError::Invalid { what: "limits", .. }),
        "{error:?}"
    );
}

#[test]
fn result_of_the_wrong_shape_is_a_protocol_error() {
    let error = sandbox()
        .run::<Vec<u8>>(selftest::ECHO, &Value::Null, &[], &limits())
        .unwrap_err();
    assert!(matches!(error, SandboxError::Protocol { .. }), "{error:?}");
}

// A binary that does not route the hidden subcommand exits with an ordinary code and
// no response; that must be reported as such, not as a crash.
#[test]
fn worker_without_the_child_entry_is_reported() {
    let sandbox = Sandbox::new(Worker::Binary("/usr/bin/true".into()));
    let error = sandbox.probe(&limits()).unwrap_err();
    assert!(
        matches!(error, SandboxError::WorkerExited { .. }),
        "{error:?}"
    );
    let message = error.to_string();
    assert!(message.contains("without a response"), "{message}");
}

// The supervisor's deadline is not the only wall-clock bound. When nobody supervises
// (a supervisor that died on a platform without a parent-death signal), the in-child
// watchdog aborts the child and leaves its marker on stderr.
#[test]
fn wall_watchdog_aborts_a_child_nobody_supervises() {
    let limits = Limits {
        wall_time_ms: 200,
        cpu_time_ms: 10_000,
        ..limits()
    };
    let mut child = Command::new(PROBE)
        .arg(CHILD_SUBCOMMAND)
        .arg(selftest::SLEEP)
        .env_clear()
        .env(LIMITS_ENV, serde_json::to_string(&limits).unwrap())
        .env(PARENT_PID_ENV, std::process::id().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(&encode_json_frame(&json!({ "ms": 30_000 })).unwrap())
        .unwrap();
    stdin.write_all(&encode_frame(b"")).unwrap();
    drop(stdin);
    let started = Instant::now();
    let output = child.wait_with_output().unwrap();
    let elapsed = started.elapsed();
    assert_eq!(output.status.signal(), Some(6), "SIGABRT from the watchdog");
    assert!(elapsed < 10 * SECOND, "not the 30 s sleep: {elapsed:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(WALL_TIMEOUT_MARKER.trim_end()), "{stderr}");
    assert!(output.stdout.is_empty(), "no response frame was written");
}

#[test]
fn concurrent_runs_from_many_threads_do_not_interfere() {
    let sandbox = sandbox();
    let runs = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for thread in 0..4 {
            let sandbox = &sandbox;
            let runs = &runs;
            scope.spawn(move || {
                for round in 0..6 {
                    let args = json!({ "thread": thread, "round": round });
                    let echo: Value = sandbox
                        .run(selftest::ECHO, &args, &vec![thread as u8; round], &limits())
                        .unwrap();
                    assert_eq!(echo["args"], args);
                    assert_eq!(echo["input_len"], json!(round));
                    runs.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    assert_eq!(runs.load(Ordering::Relaxed), 24);
}

// The probe binary doubles as an operator diagnostic: on Linux it must pass its own
// check, and its hidden child mode must stay hidden from a normal invocation.
#[test]
fn probe_binary_reports_a_healthy_host() {
    let output = Command::new(PROBE).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if cfg!(target_os = "linux") {
        assert!(
            output.status.success(),
            "stdout: {stdout}\nstderr: {stderr}"
        );
        assert!(
            stdout.contains(&format!("{:<22}{}", "syscall_filter", "ok")),
            "{stdout}"
        );
        assert!(
            stdout.contains(&format!("{:<22}{}", "open_root", "PermissionDenied")),
            "{stdout}"
        );
    }
    assert!(stderr.contains("RESULT:"), "{stderr}");
}
