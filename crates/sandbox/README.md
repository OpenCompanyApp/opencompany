# opencompany-sandbox

Runs untrusted parsing in a disposable child process with bounded resources.
Framework-free; the only dependencies are `rustix`, `seccompiler`, `close_fds`, `serde`
and `thiserror`. No `unsafe` in this crate: every syscall goes through a crate that
encapsulates it.

- **Wire contract:** `protocol.rs`. Four-byte big-endian length prefix per frame; a JSON
  header (arguments) and a raw input frame go to the child on stdin, one JSON response
  frame comes back on stdout, stderr is a diagnostics pipe.
- **Child entry:** `child.rs` + `isolation.rs` + `seccomp.rs`. Inherited descriptors
  first (safe Rust cannot close a raw descriptor, so the child marks them close-on-exec
  and executes itself once more when any leaked), then `setrlimit`, a wall-clock
  watchdog thread, the seccomp allowlist, and only then the first byte of input.
- **Supervisor:** `supervisor.rs`. One `poll` loop over three non-blocking pipes, the
  deadline checked every iteration, the child killed and reaped on every path.

## Wiring it into a host binary

```rust
use opencompany_sandbox::{is_child_invocation, run_child, Registry, Sandbox, Worker};

let registry = Registry::new().register("extract", extract::payload).clone();
if is_child_invocation() {
    run_child(&registry);
}
let sandbox = Sandbox::new(Worker::CurrentExe).with_payload("extract", extract::payload);
```

`Worker::CurrentExe` re-executes the running binary (one deployed file). A binary that
exits without a response is reported as `SandboxError::WorkerExited`. Invalid response bytes fail the frame checks.
`Worker::Binary(path)` runs a helper that implements the child entry instead, for
deployments that prefer a small worker over re-executing the server.

Call `Sandbox::probe` at startup. It returns an `IsolationReport`; on Linux
`report.gaps()` must be empty. Log the gaps elsewhere, or refuse to extract.

## What a child cannot do (Linux)

| Layer | Mechanism | Typed error |
|---|---|---|
| Memory | `RLIMIT_AS`, hard limit lowered to match | `MemoryLimit` |
| CPU | `RLIMIT_CPU`, whole seconds rounded up | `CpuLimit` |
| Wall clock | supervisor `SIGKILL` at the deadline, plus an in-child watchdog | `WallTimeout` |
| Output | frame cap on both sides | `OutputTooLarge` |
| Crash / panic | separate process, `catch_unwind` | `Crashed { signal }` / `Payload` |
| Files, network, exec, ptrace, signals to others | seccomp allowlist, default `EPERM` | payload sees `PermissionDenied` |
| Inherited descriptors | closed at entry | `IsolationReport::descriptors_closed` |
| Supervisor death | `PR_SET_PDEATHSIG` | kernel kills the child |

The seccomp allowlist is in `src/seccomp.rs`, one line per syscall with its reason.
`tgkill` is allowed only against the child's own process (what `abort` needs), so a
compromised parser cannot signal the supervisor.

Render payloads registered with `Registry::register_threaded` can start POSIX
threads with exactly the shared-process flags. The filter still rejects process
creation, namespace flags, and all file, network and external signal operations.
A separate filter rejects `clone3` so libc uses the inspectable `clone` arguments.

## Platform gaps

- **Linux:** every layer above is enforced by the kernel. Tested in CI on x86_64;
  aarch64 compiles the same allowlist.
- **macOS:** `setrlimit`, descriptor close and the watchdog apply. There is no
  parent-death signal, the kernel does not enforce `RLIMIT_AS`, and no syscall filter
  is installed (that needs a Seatbelt profile). Development only.
- **Other systems:** do not compile.

## Operator probe

`oc-sandbox-probe` runs the probe and the confinement selftest against itself and exits
`0` when the host fully confines children, `1` when a layer is missing, `2` when the
sandbox could not run (for example a container policy that forbids `seccomp()`).

## Tests

`cargo test -p opencompany-sandbox` spawns the real probe binary through the real child
entry: clean path, allocation bomb, CPU loop, wall-clock deadline, oversized output,
abort, panic, stderr flood, confinement, inherited descriptors, an unsupervised child,
and concurrent runs. Run them again with `--features serde_json/arbitrary_precision`.
