# VFS shell

This framework-free crate executes the ported virtual commands against a
workspace-bound `Filesystem`. The PHP baseline vectors live under
`tests/conformance/vfs-shell`. The conformance ratchet replays every shell
vector and requires it to match by command family and case name. Mutation,
browse, limits and paging, long options, and shell cases all pass. The
crate also tests individual engines and the host interfaces.

## Syntax and execution

The compatibility lexer preserves PHP diagnostics, redirection order, raw
source spans and quote masks. It lowers to `Script`, whose pipelines contain
executable stages. The dispatcher takes a resolved argv and operates on that
stage's stdin and descriptors. Grammar can grow by adding compound stages and
lowering their leaf commands into this dispatcher. Compound stages can run a
nested script with the same execution context. Word expansion belongs before
argv dispatch so variables, substitutions and globbing can respect quoting.

[brush-parser](https://docs.rs/brush-parser/latest/brush_parser/) provides a
Bash AST and separate parsers for words, arithmetic and test expressions.
Keep the compatibility lexer for this slice to preserve the existing syntax
vectors and refusal messages. For GIN-2799, adapt a rich parser to the shell's
stages and expansion inputs. Keep the executor, virtual command resolution,
budget accounting and approval checks in OpenCompany.

Current runs bound source size, execution steps, content, displayed output
and recursive walks. Commands and writes check monotonic elapsed time at
execution boundaries. Host adapters must enforce their own I/O deadlines.
Nested substitution, loops and calls will share the script meter and need
iteration and call-depth limits. The shell executes virtual commands only.

The awk and jq engines share the script meter when evaluating expressions,
loops or generated streams. Each engine also caps recursion, intermediate
allocations and output before handing bytes back to the shell. Their inputs
come through the same governed file reads as other pipeline commands.

## Host contract

- `Session` is serializable and supplied by the app per agent and run.
  The current executor carries cwd and exit status across calls. It stores
  the remaining session fields for GIN-2808. The app supplies sanitized
  history and owns retention.
- `CommandRegistry` holds the built-ins and app-provided commands. The
  shared `Command` interface receives stdin, argv, a session, budgets,
  workspace storage and the policy callback. The registry resolves virtual
  `/bin/NAME` paths and exposes names and documentation for discovery.
  The app can register permission-filtered tool entries for GIN-2810.
  For the read-only `sql` command, use `SqlArgs::parse` in preflight and at
  invocation, and `sql_segment` to route budgeted results and truncation
  through separate shell streams. The host supplies the query engine and
  the authorized sources.
- The same `Filesystem` instance serves reads, writes and patches.
  Appends and in-place edits pass the version of the bytes they read.
  Directory creation, touch, copy, move, remove and truncate also stage
  through this interface. The mount rechecks resource permissions for every
  effect and handles atomic preconditions, including replacement during move.
  For GIN-2800, the app can supply one copy-on-write overlay per run and
  commit the resulting change set through policy, approval and audit.
- `execute_with_options` accepts dry-run mode (GIN-2825). The host supplies a
  disposable overlay that serves staged writes to subsequent reads. The
  runner returns the intended changes alongside the shell output and discards
  the preview. Dry-run uses a copy of the session. App commands must opt in
  and route their effects through that overlay.
- Explicit batches can call `CommandContext::run_item` with a stable item key
  (GIN-2820). The runner tags staged effects with that key and returns item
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

## PHP baseline exceptions

The recorded PHP vectors already show newline separators, status-driven
conditionals, multi-operand mutation handling, file operands for filters,
full-content append and archive input, select comparisons and unified diff.
Code Mode outcomes belong to the app bridge. The short cat display case
records a PHP truncation-marker fragment with a false truncation flag. Rust
keeps the file prefix, emits a complete marker and sets the flag using that
vector's `expected_fix`.

Archive readers use complete VFS reads for files and byte-preserving input for
pipes. Extraction validates the full set of members before authorizing writes.
It rejects unsafe paths, incomplete bodies and archives beyond the shell's
entry and decompression budgets. Tar extraction requires an end-of-archive
block so a prefix cut at a member boundary cannot be extracted. Gzip and ZIP have a 200:1 expansion limit
in addition to the absolute output cap.
