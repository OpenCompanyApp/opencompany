//! Payloads that exercise the sandbox itself.
//!
//! These payloads have no product behaviour. Each one does exactly the thing a hostile
//! or buggy parser would do (allocate without bound, spin, flood a pipe, abort, panic,
//! reach for the file system or the network) so the crate's tests and the
//! `oc-sandbox-probe` binary can prove the supervisor answers with the right typed error
//! and that the child cannot do damage. They are also the regression suite for the
//! syscall allowlist: anything a parser legitimately needs shows up here as an unexplained
//! `EPERM`.
//!
//! None of them writes a file or opens a connection, even on a platform without a syscall
//! filter: the confinement probe first checks whether opens are refused and skips the
//! attempts that could otherwise succeed.

use crate::payload::{ChildContext, PayloadError, Registry};
use serde_json::{Value, json};
use std::io::Write;
use std::time::Duration;

/// Returns its arguments and facts about its input.
pub const ECHO: &str = "selftest.echo";
/// Allocates `bytes` bytes in one go; the default is far above any sane limit.
pub const ALLOC_BOMB: &str = "selftest.alloc-bomb";
/// Spins forever without allocating.
pub const CPU_LOOP: &str = "selftest.cpu-loop";
/// Sleeps for `ms` milliseconds.
pub const SLEEP: &str = "selftest.sleep";
/// Returns a `bytes`-long string.
pub const OUTPUT_FLOOD: &str = "selftest.output-flood";
/// Calls `abort`.
pub const ABORT: &str = "selftest.abort";
/// Panics with `message`.
pub const PANIC: &str = "selftest.panic";
/// Writes `bytes` bytes to stderr, then succeeds.
pub const STDERR_FLOOD: &str = "selftest.stderr-flood";
/// Prints to stdout, which corrupts the protocol stream.
pub const STDOUT_NOISE: &str = "selftest.stdout-noise";
/// Writes a well-formed frame longer than the cap straight to stdout, bypassing the
/// child's own output check: only the supervisor's cap can refuse it.
pub const STDOUT_RAW_FRAME: &str = "selftest.stdout-raw-frame";
/// Tries the things the sandbox forbids and reports what happened.
pub const CONFINE: &str = "selftest.confine";
/// Repeat confinement checks with same-process threads enabled.
pub const CONFINE_THREADED: &str = "selftest.confine-threaded";

/// Registers every selftest payload.
pub fn register(registry: &mut Registry) -> &mut Registry {
    registry
        .register(ECHO, echo)
        .register(ALLOC_BOMB, alloc_bomb)
        .register(CPU_LOOP, cpu_loop)
        .register(SLEEP, sleep)
        .register(OUTPUT_FLOOD, output_flood)
        .register(ABORT, abort)
        .register(PANIC, panic)
        .register(STDERR_FLOOD, stderr_flood)
        .register(STDOUT_NOISE, stdout_noise)
        .register(STDOUT_RAW_FRAME, stdout_raw_frame)
        .register(CONFINE, confine)
        .register_threaded(CONFINE_THREADED, confine)
}

fn u64_arg(args: &Value, name: &str, default: u64) -> u64 {
    args.get(name).and_then(Value::as_u64).unwrap_or(default)
}

fn echo(args: &Value, input: &[u8], _context: &ChildContext) -> Result<Value, PayloadError> {
    Ok(json!({
        "args": args,
        "input_len": input.len(),
        "first": input.first().copied(),
        "last": input.last().copied(),
    }))
}

fn alloc_bomb(args: &Value, _input: &[u8], _context: &ChildContext) -> Result<Value, PayloadError> {
    // `alloc_zeroed` reserves the whole range up front, so the address-space limit
    // refuses it before a single page is touched.
    let bytes = u64_arg(args, "bytes", 64 << 30) as usize;
    let bomb = vec![0u8; bytes];
    Ok(json!({ "allocated": bomb.len() }))
}

fn cpu_loop(_args: &Value, _input: &[u8], _context: &ChildContext) -> Result<Value, PayloadError> {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    loop {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        std::hint::black_box(state);
    }
}

fn sleep(args: &Value, _input: &[u8], _context: &ChildContext) -> Result<Value, PayloadError> {
    let ms = u64_arg(args, "ms", 10_000);
    std::thread::sleep(Duration::from_millis(ms));
    Ok(json!({ "slept_ms": ms }))
}

fn output_flood(
    args: &Value,
    _input: &[u8],
    _context: &ChildContext,
) -> Result<Value, PayloadError> {
    let bytes = u64_arg(args, "bytes", 16 << 20) as usize;
    Ok(Value::String("x".repeat(bytes)))
}

fn abort(_args: &Value, _input: &[u8], _context: &ChildContext) -> Result<Value, PayloadError> {
    std::process::abort()
}

fn panic(args: &Value, _input: &[u8], _context: &ChildContext) -> Result<Value, PayloadError> {
    let message = args
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("deliberate panic");
    panic!("{message}");
}

fn stderr_flood(
    args: &Value,
    _input: &[u8],
    _context: &ChildContext,
) -> Result<Value, PayloadError> {
    // Written in chunks with no flush in between: if the supervisor did not drain
    // stderr while waiting for the response, this would block forever.
    let bytes = u64_arg(args, "bytes", 1 << 20) as usize;
    let mut stderr = std::io::stderr().lock();
    let mut written = 0;
    while written < bytes {
        let chunk = bytes.min(written + 64 * 1024) - written;
        stderr
            .write_all(&vec![b'e'; chunk])
            .map_err(|error| PayloadError::new("stderr_flood", error.to_string()))?;
        written += chunk;
    }
    Ok(json!({ "written": written }))
}

fn stdout_noise(
    _args: &Value,
    _input: &[u8],
    _context: &ChildContext,
) -> Result<Value, PayloadError> {
    println!("a payload must never write to stdout");
    Ok(json!({ "noisy": true }))
}

fn stdout_raw_frame(
    args: &Value,
    _input: &[u8],
    _context: &ChildContext,
) -> Result<Value, PayloadError> {
    // A length-prefixed frame of `bytes` filler, written straight to the descriptor.
    // Nothing in the payload API allows this on purpose; a compromised child could.
    let bytes = u64_arg(args, "bytes", 1 << 20) as usize;
    let stdout = std::io::stdout();
    let _ = rustix::io::write(&stdout, crate::protocol::frame_header(bytes).as_slice());
    let chunk = vec![b'x'; 64 * 1024];
    let mut sent = 0;
    while sent < bytes {
        let end = chunk.len().min(bytes - sent);
        let written = rustix::io::write(&stdout, &chunk[..end])
            .map_err(|errno| PayloadError::new("stdout", errno.to_string()))?;
        if written == 0 {
            break;
        }
        sent += written;
    }
    Ok(Value::Null)
}

/// Reports how each forbidden operation ended. Values are `io::ErrorKind` names or
/// `"allowed"`; `"skipped"` when there is no syscall filter and the attempt could have
/// succeeded.
fn confine(_args: &Value, _input: &[u8], _context: &ChildContext) -> Result<Value, PayloadError> {
    let outcome = |result: Result<(), std::io::Error>| match result {
        Ok(()) => "allowed".to_string(),
        Err(error) => format!("{:?}", error.kind()),
    };
    let open = std::fs::File::open("/").map(|_| ());
    let open = outcome(open);
    // Without a filter the following attempts would create a file and run a program.
    let filtered = open != "allowed";
    let (read, write, network, exec, thread) = if filtered {
        (
            outcome(std::fs::read("/etc/hosts").map(|_| ())),
            outcome(std::fs::write("/tmp/oc-sandbox-probe", b"x")),
            outcome(std::net::TcpStream::connect("127.0.0.1:9").map(|_| ())),
            outcome(std::process::Command::new("/bin/true").status().map(|_| ())),
            outcome(std::thread::Builder::new().spawn(|| 1).map(|_| ())),
        )
    } else {
        (
            "skipped".to_string(),
            "skipped".to_string(),
            "skipped".to_string(),
            "skipped".to_string(),
            "skipped".to_string(),
        )
    };
    Ok(json!({
        "open_root": open,
        "read_file": read,
        "write_file": write,
        "connect": network,
        "exec": exec,
        "spawn_thread": thread,
    }))
}
