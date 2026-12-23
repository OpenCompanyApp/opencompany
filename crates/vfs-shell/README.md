# VFS shell

This framework-free crate executes virtual shell commands against a
workspace-bound `Filesystem`. [The VFS page](../../docs/architecture/vfs.md)
describes the shell as an agent sees it. The conformance test replays every
vector under [`tests/conformance/vfs-shell`](../../tests/conformance/vfs-shell/README.md);
the crate also tests individual engines and the host interfaces.

## Syntax and execution

The lexer preserves redirection order, raw source spans and quote masks. It
lowers to `Script`, whose pipelines contain executable stages. The dispatcher
takes a resolved argv and operates on that stage's stdin and descriptors.
Pipes, `;`, `&&`, `||`, `!`, redirections, here-documents and globs work.
Variables, substitutions, loops and functions do not exist yet. New grammar
adds compound stages that lower their leaf commands into the same dispatcher,
and word expansion belongs before argv dispatch so it can respect quoting.

Runs bound source size, execution steps, content, displayed output and
recursive walks. Commands and writes check monotonic elapsed time at
execution boundaries. Host adapters must enforce their own I/O deadlines.
The shell executes virtual commands only and never starts a host process.

The awk and jq engines share the script meter when evaluating expressions,
loops or generated streams. Each engine also caps recursion, intermediate
allocations and output before handing bytes back to the shell. Their inputs
come through the same governed file reads as other pipeline commands.

## Host contract

- `Session` is serializable and supplied by the app per agent and run.
  The executor carries cwd and exit status across calls. The other fields
  (variables, functions, aliases, options, history) are stored and not used
  yet. The app owns retention.
- `CommandRegistry` holds the built-ins and app-provided commands. The
  shared `Command` interface receives stdin, argv, a session, budgets,
  workspace storage and the policy callback. The registry resolves virtual
  `/bin/NAME` paths and exposes names and documentation for discovery.
  Avok registers a command for every tool the agent may use.
  For the read-only `sql` command, use `SqlArgs::parse` in preflight and at
  invocation, and `sql_segment` to route budgeted results and truncation
  through separate shell streams. The host supplies the query engine and
  the authorized sources.
- The same `Filesystem` instance serves reads, writes and patches.
  Appends and in-place edits pass the version of the bytes they read.
  Directory creation, touch, copy, move, remove and truncate also stage
  through this interface. The mount rechecks resource permissions for every
  effect and handles atomic preconditions, including replacement during move.
  Avok supplies one copy-on-write overlay per invocation and commits the
  resulting change set through policy, approval and audit.
- `execute_with_options` accepts dry-run mode. The host supplies a
  disposable overlay that serves staged writes to subsequent reads. The
  runner returns the intended changes alongside the shell output and discards
  the preview. Dry-run uses a copy of the session. App commands must opt in
  and route their effects through that overlay.
- Explicit batches can call `CommandContext::run_item` with a stable item key.
  The runner tags staged effects with that key and returns item
  receipts, including on approval pauses. The host checks receipt scope and
  forwards successful apply receipts only after their effects are durable.
  Each `xargs` invocation uses this receipt contract. Its key binds the
  source stage, enclosing batch, item position and arguments. Host receipts
  remain scoped to the exact batch and become resumable after durable apply.
- Mount adapters own authentication and binding of opaque cursor tokens.
  Listing and read adapters return opaque tokens. The shell's `find`
  continuation uses the host's cursor codec and binds the decoded state to
  the roots, exact query and workspace/agent scope. A continuation grants no
  resource access. Resumed operations repeat normal permission checks.

## Archives

Archive readers use complete VFS reads for files and byte-preserving input for
pipes. Extraction validates the full set of members before authorizing writes.
It rejects unsafe paths, incomplete bodies and archives beyond the shell's
entry and decompression budgets. Tar extraction requires an end-of-archive
block so a prefix cut at a member boundary cannot be extracted. Gzip and ZIP have a 200:1 expansion limit
in addition to the absolute output cap.
