//! The supervisor: the parent side of a sandboxed run.
//!
//! One [`Sandbox::run`] runs one child. The supervisor spawns the worker, hands it the
//! arguments and the input over a pipe, and serves three descriptors from one `poll`
//! loop. That shape is deliberate: a child that floods stderr, or one that dies halfway
//! through reading a large input, must never leave the supervisor blocked on one pipe
//! while the deadline passes. The deadline is checked on every iteration, so the
//! supervisor never waits on the child's exit ahead of its watchdog.
//!
//! The supervisor is the authority on the limits a child cannot be trusted with:
//!
//! - the input size, refused before anything is spawned;
//! - the wall-clock budget: `SIGKILL` at the deadline, then a reap;
//! - the output cap: a frame whose declared length exceeds the cap is refused by its
//!   length alone, before its body is read.
//!
//! Every other outcome is classified from the child's exit status and the tail of its
//! stderr into a typed [`SandboxError`]. The child is killed and reaped on every return
//! path, so no run leaves a process behind.
//!
//! Calls block for the duration of the run. An async host wraps them in its blocking
//! task pool; the crate itself stays runtime-free.

use crate::child::{CHILD_SUBCOMMAND, LIMITS_ENV, PARENT_PID_ENV};
use crate::error::{STDERR_TAIL_BYTES, SandboxError, StderrTail};
use crate::isolation::{self, EXIT_PROTOCOL, WALL_TIMEOUT_MARKER};
use crate::limits::Limits;
use crate::payload::{PROBE_PAYLOAD, PayloadError, PayloadFn, Registry};
use crate::protocol::{
    self, FRAME_HEADER_BYTES, FrameDecoder, FrameError, MAX_HEADER_BYTES, Response, codes,
};
use rustix::event::{PollFd, PollFlags};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::time::Timespec;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Largest read or write per loop iteration. Pipe buffers are smaller, so this only
/// bounds how often the loop re-checks the deadline.
const IO_CHUNK: usize = 64 * 1024;

/// Upper bound on one `poll` wait, so exit detection and the deadline stay responsive
/// when no descriptor becomes ready.
const POLL_SLICE: Duration = Duration::from_millis(100);

/// Which executable the supervisor re-executes as the sandboxed child.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Worker {
    /// The running executable, which must route the hidden subcommand to
    /// [`crate::run_child`] from the first line of its `main`. One deployed binary serves
    /// both roles.
    CurrentExe,
    /// A helper binary that implements the child entry, such as a dedicated extract
    /// worker installed next to the host.
    Binary(PathBuf),
}

/// Runs payloads in sandboxed children.
#[derive(Clone, Debug)]
pub struct Sandbox {
    worker: Worker,
    registry: Registry,
}

impl Sandbox {
    /// A sandbox that spawns `worker` and knows only the built-in probe payload.
    pub fn new(worker: Worker) -> Self {
        Self {
            worker,
            registry: Registry::new(),
        }
    }

    /// The same sandbox with one more payload registered.
    pub fn with_payload(mut self, name: &'static str, payload: PayloadFn) -> Self {
        self.registry.register(name, payload);
        self
    }

    /// The payload registry, for registering several payloads at once.
    pub fn registry_mut(&mut self) -> &mut Registry {
        &mut self.registry
    }

    /// The executable this sandbox spawns.
    pub fn worker(&self) -> &Worker {
        &self.worker
    }

    /// Runs `payload` on `input` under `limits` and returns its result typed.
    ///
    /// The call blocks until the child answers, dies or runs out of time. Every failure
    /// is a [`SandboxError`]; a payload failure arrives as [`SandboxError::Payload`] with
    /// the payload's own error untouched, except `output_too_large`, which is promoted to
    /// [`SandboxError::OutputTooLarge`] because the supervisor owns that limit.
    pub fn run<T: DeserializeOwned>(
        &self,
        payload: &str,
        args: &Value,
        input: &[u8],
        limits: &Limits,
    ) -> Result<T, SandboxError> {
        let response = supervise(&self.worker, &self.registry, payload, args, input, limits)?;
        let (outcome, _) = response.into_outcome();
        let outcome = outcome.map_err(|error| SandboxError::Protocol {
            detail: error.to_string(),
        })?;
        match outcome {
            Ok(result) => serde_json::from_value(result).map_err(|error| SandboxError::Protocol {
                detail: format!("payload result does not match the expected type: {error}"),
            }),
            Err(error) => Err(payload_failure(error, limits)),
        }
    }

    /// Runs the built-in probe and returns which isolation layers this host provides.
    /// Call it at startup to log the [`isolation::IsolationReport::gaps`], or to refuse
    /// to extract documents on a host that lacks full confinement.
    pub fn probe(&self, limits: &Limits) -> Result<isolation::IsolationReport, SandboxError> {
        let response = supervise(
            &self.worker,
            &self.registry,
            PROBE_PAYLOAD,
            &Value::Null,
            &[],
            limits,
        )?;
        let (outcome, report) = response.into_outcome();
        outcome
            .map_err(|error| SandboxError::Protocol {
                detail: error.to_string(),
            })?
            .map_err(|error| payload_failure(error, limits))?;
        Ok(report)
    }
}

fn payload_failure(error: PayloadError, limits: &Limits) -> SandboxError {
    if error.code == codes::OUTPUT_TOO_LARGE {
        SandboxError::OutputTooLarge {
            limit: limits.max_output_bytes,
        }
    } else {
        SandboxError::Payload(error)
    }
}

/// Validates, spawns, drives and reaps one child.
fn supervise(
    worker: &Worker,
    registry: &Registry,
    payload: &str,
    args: &Value,
    input: &[u8],
    limits: &Limits,
) -> Result<Response, SandboxError> {
    limits
        .validate()
        .map_err(|error| SandboxError::invalid("limits", error.to_string()))?;
    if !registry.contains(payload) {
        return Err(SandboxError::invalid(
            "payload name",
            format!("`{payload}` is not registered"),
        ));
    }
    // Refused here, where it costs nothing; the child would refuse it too.
    if input.len() as u64 > limits.max_input_bytes {
        return Err(SandboxError::InputTooLarge {
            size: input.len(),
            limit: limits.max_input_bytes,
        });
    }
    let header = protocol::encode_json_frame(args)
        .map_err(|error| SandboxError::invalid("arguments", error.to_string()))?;
    if header.len() as u64 > MAX_HEADER_BYTES + protocol::FRAME_HEADER_BYTES as u64 {
        return Err(SandboxError::invalid(
            "arguments",
            "exceed the 256 KiB header limit",
        ));
    }
    let mut child = ChildProcess::spawn(worker, payload, limits)?;
    let outcome = child.drive(&header, input, limits);
    // Reap on every return path; after a completed run both calls are no-ops.
    let _ = child.handle.kill();
    let _ = child.handle.wait();
    outcome
}

/// A spawned child with its three pipes in non-blocking mode.
struct ChildProcess {
    handle: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    chunk: Vec<u8>,
}

/// State carried across the poll loop of one run.
struct Session<'a> {
    outbound: Outbound<'a>,
    decoder: FrameDecoder,
    tail: Tail,
}

/// Which pipes `poll` found ready, as a plain value so no pipe stays borrowed.
#[derive(Debug, Default, PartialEq, Eq)]
struct Ready {
    stdin: bool,
    stdout: bool,
    stderr: bool,
}

/// Which pipe a `poll` entry refers to.
#[derive(Clone, Copy)]
enum Place {
    Stdin,
    Stdout,
    Stderr,
}

impl ChildProcess {
    /// Spawns the worker in child mode. The environment is cleared first: no secret,
    /// locale or allocator setting from the host crosses into the child, and the child
    /// receives exactly the two variables it reads.
    fn spawn(worker: &Worker, payload: &str, limits: &Limits) -> Result<Self, SandboxError> {
        let program = match worker {
            Worker::CurrentExe => {
                std::env::current_exe().map_err(|source| SandboxError::Spawn { source })?
            }
            Worker::Binary(path) => path.clone(),
        };
        let limits_json = serde_json::to_string(limits)
            .map_err(|error| SandboxError::invalid("limits", error.to_string()))?;
        let mut command = Command::new(&program);
        command
            .arg(CHILD_SUBCOMMAND)
            .arg(payload)
            .env_clear()
            .env(LIMITS_ENV, limits_json)
            .env(PARENT_PID_ENV, std::process::id().to_string())
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut handle = command
            .spawn()
            .map_err(|source| SandboxError::Spawn { source })?;
        match connect_pipes(&mut handle) {
            Ok(pipes) => Ok(Self {
                handle,
                stdin: Some(pipes.stdin),
                stdout: Some(pipes.stdout),
                stderr: Some(pipes.stderr),
                chunk: vec![0u8; IO_CHUNK],
            }),
            Err(source) => {
                // The child exists; it must not outlive a failed setup.
                let _ = handle.kill();
                let _ = handle.wait();
                Err(source)
            }
        }
    }

    /// Drives one run to its end: a response, a death or the deadline.
    fn drive(
        &mut self,
        header: &[u8],
        input: &[u8],
        limits: &Limits,
    ) -> Result<Response, SandboxError> {
        let deadline = Instant::now() + limits.wall_time();
        let mut session = Session {
            outbound: Outbound::new(header, input),
            decoder: FrameDecoder::new(limits.max_output_bytes),
            tail: Tail::new(STDERR_TAIL_BYTES),
        };
        // A complete frame alone is insufficient. A worker that hangs or crashes
        // after sending it must still be rejected.
        let status = loop {
            self.check_deadline(deadline, limits)?;
            self.poll_once(&mut session, deadline, limits.max_output_bytes)?;
            self.check_deadline(deadline, limits)?;
            if let Some(exited) = self.handle.try_wait()? {
                break exited;
            }
        };
        self.drain(&mut session, deadline, limits)?;
        finish(session, status, limits)
    }

    /// The caller kills and reaps the child on every unsuccessful return.
    fn check_deadline(&self, deadline: Instant, limits: &Limits) -> Result<(), SandboxError> {
        if Instant::now() >= deadline {
            return Err(SandboxError::WallTimeout {
                ms: limits.wall_time_ms,
            });
        }
        Ok(())
    }

    /// One poll iteration over whichever pipes are still open.
    fn poll_once(
        &mut self,
        session: &mut Session<'_>,
        deadline: Instant,
        output_limit: u64,
    ) -> Result<(), SandboxError> {
        let Session {
            outbound,
            decoder,
            tail,
        } = session;
        if outbound.pending() && self.stdin.is_none() {
            outbound.abandon();
        }
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(POLL_SLICE);
        let ready = self.wait(timeout)?;
        if ready.stdin {
            self.write_stdin(outbound)?;
        }
        if ready.stdout {
            self.read_stdout(decoder, output_limit)?;
        }
        if ready.stderr {
            self.read_stderr(tail)?;
        }
        Ok(())
    }

    /// Waits up to `timeout` for any open pipe and reports which are ready. The borrow
    /// of the pipes ends with the `poll` call, before anything is read or written.
    fn wait(&self, timeout: Duration) -> Result<Ready, SandboxError> {
        let mut pollers: Vec<PollFd> = Vec::with_capacity(3);
        let mut places: Vec<Place> = Vec::with_capacity(3);
        if let Some(stdin) = &self.stdin {
            pollers.push(PollFd::new(stdin, PollFlags::OUT));
            places.push(Place::Stdin);
        }
        if let Some(stdout) = &self.stdout {
            pollers.push(PollFd::new(stdout, PollFlags::IN));
            places.push(Place::Stdout);
        }
        if let Some(stderr) = &self.stderr {
            pollers.push(PollFd::new(stderr, PollFlags::IN));
            places.push(Place::Stderr);
        }
        let mut ready = Ready::default();
        let timeout = Timespec::try_from(timeout).unwrap_or_default();
        match rustix::event::poll(&mut pollers, Some(&timeout)) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => return Ok(ready),
            Err(errno) => return Err(io::Error::from(errno).into()),
        }
        let any = PollFlags::OUT | PollFlags::IN | PollFlags::ERR | PollFlags::HUP;
        for (poller, place) in pollers.iter().zip(places) {
            if !poller.revents().intersects(any) {
                continue;
            }
            match place {
                Place::Stdin => ready.stdin = true,
                Place::Stdout => ready.stdout = true,
                Place::Stderr => ready.stderr = true,
            }
        }
        Ok(ready)
    }

    fn write_stdin(&mut self, outbound: &mut Outbound<'_>) -> Result<(), SandboxError> {
        let Self { stdin, .. } = self;
        let Some(stdin) = stdin.as_mut() else {
            return Ok(());
        };
        match stdin.write(outbound.chunk()) {
            Ok(0) => Err(io::Error::new(
                ErrorKind::WriteZero,
                "sandbox child stopped reading its input",
            )
            .into()),
            Ok(written) => {
                outbound.advance(written);
                if outbound.finished() {
                    // Close stdin so the child sees the end of its input.
                    drop(self.stdin.take());
                }
                Ok(())
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
            {
                Ok(())
            }
            // The child is gone or refused the request (failed isolation, input over
            // its cap). Its exit status or error frame says why; stop writing.
            Err(error) if error.kind() == ErrorKind::BrokenPipe => {
                outbound.abandon();
                drop(self.stdin.take());
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Reads one chunk and rejects a bad length or trailing data immediately.
    fn read_stdout(
        &mut self,
        decoder: &mut FrameDecoder,
        output_limit: u64,
    ) -> Result<bool, SandboxError> {
        let Some(stdout) = self.stdout.as_mut() else {
            return Ok(false);
        };
        match stdout.read(&mut self.chunk) {
            Ok(0) => {
                self.stdout = None;
                Ok(false)
            }
            Ok(read) => {
                decoder
                    .push(&self.chunk[..read])
                    .map_err(|error| match error {
                        FrameError::TooLarge { .. } => SandboxError::OutputTooLarge {
                            limit: output_limit,
                        },
                        other => SandboxError::Protocol {
                            detail: other.to_string(),
                        },
                    })?;
                let trailing = decoder.trailing_bytes();
                if trailing > 0 {
                    return Err(SandboxError::Protocol {
                        detail: format!("{trailing} bytes followed the response frame"),
                    });
                }
                Ok(true)
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
            {
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Reads one chunk and keeps only the bounded tail for failure diagnostics.
    fn read_stderr(&mut self, tail: &mut Tail) -> Result<bool, SandboxError> {
        let Some(stderr) = self.stderr.as_mut() else {
            return Ok(false);
        };
        match stderr.read(&mut self.chunk) {
            Ok(0) => {
                self.stderr = None;
                Ok(false)
            }
            Ok(read) => {
                tail.push(&self.chunk[..read]);
                Ok(true)
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
            {
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// A fast exit can leave a response buffered in the pipes. Consume it without
    /// waiting for a writer still holding a pipe, and keep checking the deadline.
    fn drain(
        &mut self,
        session: &mut Session<'_>,
        deadline: Instant,
        limits: &Limits,
    ) -> Result<(), SandboxError> {
        loop {
            self.check_deadline(deadline, limits)?;
            let stdout = self.read_stdout(&mut session.decoder, limits.max_output_bytes)?;
            let stderr = self.read_stderr(&mut session.tail)?;
            if !stdout && !stderr {
                return Ok(());
            }
        }
    }
}

/// Takes the pipes out of a fresh child and switches the parent's ends to non-blocking,
/// so one loop can serve all three without a thread per descriptor.
fn connect_pipes(handle: &mut Child) -> Result<Pipes, SandboxError> {
    let stdin = handle
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("sandbox child has no stdin"))?;
    let stdout = handle
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("sandbox child has no stdout"))?;
    let stderr = handle
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("sandbox child has no stderr"))?;
    set_nonblocking(&stdin)?;
    set_nonblocking(&stdout)?;
    set_nonblocking(&stderr)?;
    Ok(Pipes {
        stdin,
        stdout,
        stderr,
    })
}

struct Pipes {
    stdin: ChildStdin,
    stdout: ChildStdout,
    stderr: ChildStderr,
}

fn set_nonblocking<Fd: AsFd>(fd: &Fd) -> Result<(), SandboxError> {
    let flags = fcntl_getfl(fd).map_err(io::Error::from)?;
    fcntl_setfl(fd, flags | OFlags::NONBLOCK).map_err(io::Error::from)?;
    Ok(())
}

/// Turns the end state of a run into a response or a typed failure.
fn finish(
    mut session: Session<'_>,
    status: ExitStatus,
    limits: &Limits,
) -> Result<Response, SandboxError> {
    if status.success()
        && let Some(frame) = session.decoder.take_frame()
    {
        return serde_json::from_slice(&frame).map_err(|error| SandboxError::Protocol {
            detail: format!("response frame is not valid JSON: {error}"),
        });
    }
    Err(classify(status, &session.tail, &session.decoder, limits))
}

fn classify(
    status: ExitStatus,
    tail: &Tail,
    decoder: &FrameDecoder,
    limits: &Limits,
) -> SandboxError {
    use rustix::process::Signal;
    let tail = StderrTail::new(tail.as_bytes());
    // The in-child watchdog fired (the supervisor's own deadline kill is recorded
    // before classification and never reaches this function).
    if tail.as_str().contains(WALL_TIMEOUT_MARKER.trim_end()) {
        return SandboxError::WallTimeout {
            ms: limits.wall_time_ms,
        };
    }
    if let Some(signal) = status.signal() {
        if signal == Signal::XCPU.as_raw() {
            return SandboxError::CpuLimit;
        }
        // Rust aborts on a failed allocation after printing this line; any other abort
        // is a crash.
        if signal == Signal::ABORT.as_raw() && tail.as_str().contains("memory allocation of") {
            return SandboxError::MemoryLimit;
        }
        return SandboxError::Crashed {
            signal,
            stderr_tail: tail,
        };
    }
    if let Some(code) = status.code() {
        if let Some(layer) = isolation::layer_for_exit_code(code) {
            return SandboxError::Isolation {
                layer,
                stderr_tail: tail,
            };
        }
        if code == EXIT_PROTOCOL {
            return SandboxError::Protocol {
                detail: tail.into_string(),
            };
        }
    }
    if decoder.end_of_stream().is_err() {
        return SandboxError::Protocol {
            detail: "sandbox child exited inside its response frame".into(),
        };
    }
    SandboxError::WorkerExited {
        code: status.code(),
        signal: status.signal(),
        stderr_tail: tail,
    }
}

/// The bytes still to write to the child: the header frame, the length prefix of the
/// input frame, then the raw input. Everything is written in place; the input is never
/// copied into a frame-sized buffer. An empty part is skipped, so an empty input is a
/// four-byte frame and nothing more.
struct Outbound<'a> {
    header: &'a [u8],
    input: &'a [u8],
    /// The input frame's length prefix.
    prefix: [u8; FRAME_HEADER_BYTES],
    /// Which part is being written: 0 header, 1 prefix, 2 input.
    index: usize,
    offset: usize,
    abandoned: bool,
}

impl<'a> Outbound<'a> {
    fn new(header: &'a [u8], input: &'a [u8]) -> Self {
        Self {
            header,
            input,
            prefix: protocol::frame_header(input.len()),
            index: 0,
            offset: 0,
            abandoned: false,
        }
    }

    fn part(&self, index: usize) -> &[u8] {
        match index {
            0 => self.header,
            1 => &self.prefix,
            2 => self.input,
            _ => &[],
        }
    }

    fn pending(&self) -> bool {
        !self.abandoned && self.index < 3
    }

    fn finished(&self) -> bool {
        !self.abandoned && self.index == 3
    }

    fn chunk(&self) -> &[u8] {
        if self.abandoned {
            return &[];
        }
        let part = self.part(self.index);
        let end = self.offset.saturating_add(IO_CHUNK).min(part.len());
        &part[self.offset.min(part.len())..end]
    }

    fn advance(&mut self, written: usize) {
        self.offset += written;
        // Move on to the next part that still has bytes.
        while self.index < 3 && self.offset >= self.part(self.index).len() {
            self.index += 1;
            self.offset = 0;
        }
    }

    fn abandon(&mut self) {
        self.abandoned = true;
    }
}

/// The last `cap` bytes a child wrote to stderr, for classifying and diagnosing its exit.
struct Tail {
    bytes: Vec<u8>,
    cap: usize,
}

impl Tail {
    fn new(cap: usize) -> Self {
        Self {
            bytes: Vec::new(),
            cap,
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend_from_slice(chunk);
        let overflow = self.bytes.len().saturating_sub(self.cap);
        if overflow > 0 {
            self.bytes.drain(..overflow);
        }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The outbound queue must stream the header frame, the input's length prefix and
    // the input without copying or losing bytes, whatever the write sizes: a large
    // input is written straight from the caller's slice.
    #[test]
    fn outbound_streams_header_prefix_and_input_in_any_write_sizes() {
        let header = protocol::encode_frame(b"args");
        let input: Vec<u8> = (0..300_000u32).map(|n| n as u8).collect();
        let mut outbound = Outbound::new(&header, &input);
        let mut written = Vec::new();
        while outbound.pending() {
            let chunk = outbound.chunk();
            assert!(!chunk.is_empty(), "a pending queue always has bytes");
            assert!(chunk.len() <= IO_CHUNK);
            written.extend_from_slice(chunk);
            outbound.advance(chunk.len());
        }
        assert!(outbound.finished());
        let mut expected = header.clone();
        expected.extend_from_slice(&protocol::frame_header(input.len()));
        expected.extend_from_slice(&input);
        assert_eq!(written, expected);
        assert!(outbound.chunk().is_empty());
    }

    // An empty input is a four-byte frame; the queue must never hand the writer an
    // empty slice, which a pipe would report as a zero-byte write.
    #[test]
    fn an_empty_input_is_one_four_byte_frame_and_never_an_empty_chunk() {
        let header = protocol::encode_frame(b"args");
        let mut outbound = Outbound::new(&header, &[]);
        let mut written = Vec::new();
        while outbound.pending() {
            let chunk = outbound.chunk();
            assert!(!chunk.is_empty());
            written.extend_from_slice(chunk);
            outbound.advance(chunk.len());
        }
        let mut expected = header.clone();
        expected.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(written, expected);
        assert!(outbound.finished());
    }

    #[test]
    fn outbound_stops_short_when_abandoned() {
        let mut outbound = Outbound::new(&[0u8; 4], &[1u8; 10]);
        outbound.advance(4);
        assert_eq!(outbound.chunk(), [0, 0, 0, 10]);
        outbound.advance(4);
        assert_eq!(outbound.chunk(), [1u8; 10]);
        outbound.abandon();
        assert!(!outbound.pending());
        assert!(!outbound.finished());
        assert!(outbound.chunk().is_empty());
    }

    // A worker must exit cleanly before its complete response can be used.
    #[test]
    fn response_from_a_crashed_worker_is_discarded() {
        let limits = Limits::default();
        let mut decoder = FrameDecoder::new(limits.max_output_bytes);
        let frame = protocol::encode_json_frame(&Response::ok(
            Value::Null,
            isolation::IsolationReport::default(),
        ))
        .unwrap();
        decoder.push(&frame).unwrap();
        let session = Session {
            outbound: Outbound::new(&[], &[]),
            decoder,
            tail: Tail::new(STDERR_TAIL_BYTES),
        };
        let status = ExitStatus::from_raw(rustix::process::Signal::ABORT.as_raw());
        assert!(matches!(
            finish(session, status, &limits),
            Err(SandboxError::Crashed { .. })
        ));
    }

    #[test]
    fn tail_keeps_only_the_last_bytes() {
        let mut tail = Tail::new(8);
        tail.push(b"0123456789abcdef");
        assert_eq!(tail.as_bytes(), b"89abcdef");
        tail.push(b"gh");
        assert_eq!(tail.as_bytes(), b"abcdefgh");
        assert_eq!(StderrTail::new(tail.as_bytes()).into_string(), "abcdefgh");
    }
}
