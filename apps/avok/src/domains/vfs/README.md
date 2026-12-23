# Avok VFS mounts

Register a prefix and an adapter in `register_tools`. Routing chooses the
longest prefix on a path-component boundary. The root lists top-level data
mounts in a fixed order. Shell commands remain available under `/bin`.
Paths without an adapter return `not_found`.

Each adapter receives a checked run binding. Use an area service that accepts
the agent and represented human, and apply that service's permissions when
resolving IDs as well as friendly names. Mounts own virtual paths, formats,
and record boundaries. The host owns encrypted continuations and operation
events. Keep area storage queries in the existing repository.

`reach` names the area's own tools: the reads and writes that check a tool rule
next to the shared `vfs_*` tools. The agent's settings page builds its list of
paths and its list of tool rules from it, so add each new tool there.

`/routines` shows generated routine definitions. The routine read permission
controls access to source and results, and edits use the Routines domain.
`/approvals` and `/me/pending` show the requesting agent's visible Work records.
Only a human can decide an approval through Work. The write interface is for
database-only operations whose area writes, history, and events can roll back
together. A mount that writes to external storage needs a staging contract
before it can support dry-run.

Session state (cwd and exit status) is encrypted under the owning run. Read events coalesce by workspace,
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
table locks, then applies through the scoped domain APIs. A row that the
script only edited is compared in the edited cells. A row edit must show that
the agent read the cells it replaces: with `base`, with `version`, or because
a row query returned the row to the same script. Observing a row does not
count, because every write observes its row.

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
`app.vfs` helpers and `app.vfs.shell` see earlier drafts within the invocation,
including text writes and renders in the same Files journal.
The runtime encrypts the completed result of each callback and pins it to the
outer provider slot and callback position. A replacement Ruby guest can
replay those results while the owning invocation retains the drafts. A callback
failure discards the journal even when Ruby rescues it. Approved sets resume
publication from the frozen journal without invoking Ruby again.

## Data commands

- Run `sql --sources` to discover the relation name, canonical VFS path, and
  label of each readable Table or tabular File. For example,
  `sql --format csv 'SELECT * FROM <relation> ORDER BY "Name"'`. The engine
  loads only the authorized sources named in the statement. Table numeric
  and checkbox fields become SQL numbers and booleans. Other cells use text
  representations. Use the first sheet of an XLSX as a SQL file source.
- `sql --into /tables/by-id/<id> 'SELECT value AS "Amount" FROM <relation>'`
  appends rows to an existing Table. A friendly table name also works. Alias
  the query's columns to unique destination names or use column IDs. The full
  result must fit the write limits. The stdout format and display budget are
  independent of the staged rows.
- `cat /files/Shared/report.pdf` returns the extracted text. Images return
  dimensions and media information. Scans report `needs_ocr`. List a
  workbook to see one-based CSV projections and use, for example,
  `cat /files/Shared/budget.xlsx/1.csv` for the first sheet. `rg` searches
  the live text projection. Cache entries are scoped to the workspace and
  keyed by content, extractor revision, and kind.
- `render pdf /files/Shared/report.typ > /files/Shared/report.pdf` renders
  raw Typst. `pdf-json` accepts the PDF input object with source, data and
  virtual assets. Use `xlsx`, `docx`, or `chart` with that renderer's JSON
  input object. A chart writes SVG by default and PNG when its `png` options
  are specified. Omit the source or pass `-` to read stdin. `--out PATH`
  is also supported. Existing destinations must have the same media type.
  All output is staged in the shell's change set with a destination base.
- The worker verifies Linux isolation before executing. The installation
  controls ceilings with `VFS_WORKER_{MEMORY_BYTES,CPU_MS,WALL_MS,INPUT_BYTES,OUTPUT_BYTES}`,
  `VFS_SQL_{INPUT_BYTES,MEMORY_BYTES,TIMEOUT_MS,ROWS,SOURCES}`, and
  `VFS_RENDER_{ROWS,PAGES,COLUMNS,SOURCE_BYTES,OUTPUT_BYTES,IMAGE_WIDTH,IMAGE_HEIGHT}`.
  By default Avok re-executes itself as the worker. An absolute
  `VFS_WORKER_BINARY` can select an equivalent worker executable. The
  shell imposes its own time and stdout limits as well.
