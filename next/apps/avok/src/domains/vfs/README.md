# Avok VFS mounts

Register a prefix and an adapter in `register_tools`. Routing chooses the
longest prefix on a path-component boundary. The root lists registered top-level
prefixes. Paths without an adapter return `not_found`.

Each adapter receives a checked run binding. Use an area service that accepts
the agent and represented human, and apply that service's permissions when
resolving IDs as well as friendly names. Mounts own virtual paths, formats,
and record boundaries. The host owns encrypted continuations and operation
events. Keep area storage queries in the existing repository.

Add `/files`, `/tasks`, `/approvals`, and `/routines` when their area services
are available. Implement read projections first. The write interface is for
database-only operations whose area writes, history, and events can roll back
together. A mount that writes to external storage needs a staging contract
before it can support dry-run.

Session state is encrypted under the owning run. The shell's current grammar
persists cwd and exit status, and the same record can store variables and
functions when the grammar supports them. Read events coalesce by workspace,
actor, run, operation, and path. Mutation events share the mutation transaction.

`/workspace/changes.ndjson` resumes from a signed cursor at the committed log
position. Keep the cursor from either `vfs_read` or `cat` to poll after the
last page. Private agent-file invalidations are addressed to the writer.

The Docs mount obtains literal search candidates from the memory index under
the current actor's tree policy. Every candidate passes through the shell's
live file matcher and consumes the normal search budget.

Run an approval-gated `/bin` command as the sole command, without redirections.
The runtime can then resume the original tool slot after approval.

One shell invocation owns a private mutation view. Docs stage by canonical ID,
including creates, moves and trash state. They record the first visible
revision and verify it under the workspace write lock after the shell finishes.
Tables and Lists stage typed row and leaf-item operations with stable IDs.
Point reads and bounded listings include staged records. A staged table
export can be read in one page when it fits the read budget. A continuation
or an oversized staged collection yields `staged_read_limit`. Publication
compares first observations under the workspace lock and the affected
table locks, then applies through the scoped domain APIs.

A write failure invalidates the run's staged items even if the script handles
the error in a conditional. Dry-run discards the view and reports its staged
effects. Both paths use the same mount conversion logic. A registered
mutation tool in a compound script needs a staging adapter.

A completed change set has a publication boundary independent of shell state.
It commits the domain writes, change records, events and one receipt together.
Work can reverse supported shell writes newest first. Docs records guard
the affected subtree and the current revisions, so a later human write is
reported as a conflict. An inverse keeps its new revision, even when it restores
an earlier value.

The runtime's composed preflight rejects hard denies before staging. A set
that needs consent is sealed with its base observations and bound to the exact
runtime slot of one Work approval. The card lists operation types and object
IDs. Resumption only publishes the frozen set, and the final receipts record
each applied or aborted item. The agent's shell does not run again.

Code Mode binds each authorized callback to the same private view. Direct
`app.vfs` helpers and `app.vfs.shell` see earlier drafts within the invocation.
The runtime encrypts the completed result of each callback and pins it to the
outer provider slot and callback position. A replacement Ruby guest can
replay those results while the owning invocation retains the drafts. A callback
failure discards the journal even when Ruby rescues it. Approved sets resume
publication from the frozen journal without invoking Ruby again.
