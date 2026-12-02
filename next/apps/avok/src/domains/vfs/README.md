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

One shell invocation owns a private mutation view. Docs stage by canonical ID,
including creates, moves and trash state. They record the first visible
revision and verify it under the workspace lock before publication. Tables
and Lists currently use a transaction-backed view from their first write.
The shell sees both views, and the final transaction publishes or rolls back
all participating mounts together. Direct provider tool calls still use their
own scoped write and idempotency path.

A write failure invalidates the run's staged items even if the script handles
the error in a conditional. Dry-run discards the view and reports its staged
effects. Both paths use the same mount conversion logic. Registered tool
mutations need a staging adapter before the shell can execute them.

This slice uses the runtime's existing composed preflight. Approval of a
durable staged bundle, atomic revert coverage for document create/move/trash,
and connecting Code Mode to the same staging API are follow-up work for
GIN-2800.
