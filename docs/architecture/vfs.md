# The virtual file system and Code Mode

Agents reach company data through a virtual file system (VFS) and through Ruby scripts called Code Mode. Both use
the same tools, the same permission checks and the same write path. This page explains how it works. The details
for contributors are in the [mount adapters](../../apps/avok/src/domains/vfs/README.md) and
[shell](../../crates/vfs-shell/README.md) READMEs. What comes next is in
[Agents without a computer](../planning/computerless-tier.md).

## What an agent sees

| Path | Content |
| --- | --- |
| `/docs` | Documents |
| `/files` | Workspace files. PDF, Office files and images also have a text form |
| `/tables`, `/lists` | Tables with rows, and lists with items |
| `/tasks`, `/routines` | Agent tasks and routine definitions |
| `/channels` | Chat transcripts the agent may read |
| `/agents`, `/me` | Agent profiles, and the agent's own notes and pending approvals |
| `/approvals` | Approval requests the agent made. It can read them and never decide them |
| `/workspace` | Members, and a feed of changes that can be resumed from a cursor |
| `/tools`, `/bin` | Generated help, and every command the agent may run |

Every path belongs to one workspace. A path that an agent may not see answers `not_found`.

## Tools

- `vfs_exec` runs a shell command over these paths.
- `vfs_read`, `vfs_edit`, `vfs_write` and `vfs_patch` do one precise thing: read with line numbers and a version,
  replace exact text, write whole content, or change fields of a record.
- `code_exec` runs a Ruby script. `code_search_docs` and `code_read_doc` describe the calls it can make.

## The shell

The shell is a Rust crate that runs **virtual commands only**. It never starts a program on the server. It has
pipes, `;`, `&&`, `||`, `!`, redirection, heredocs and globs, and about 80 familiar commands such as `ls`, `rg`,
`find`, `cat`, `sed`, `awk`, `jq`, `sort`, `diff`, `tar` and `xargs`. It has no variables, loops, functions or
command substitution yet; an agent uses Code Mode for those.

Two commands work on data and documents:

- `sql` runs one read-only query over tables and tabular files the agent may read. The engine is
  [DataFusion](../../crates/sql/README.md). Only sources the agent may read are loaded.
- `render` makes a [PDF, spreadsheet, Word file or chart](../../crates/render/README.md).

Every other tool the agent may use, including tools from MCP servers, is a command in `/bin` too.

## Code Mode

A script runs in mruby, in a separate process with limits on memory, time, calls and output. It has no network,
file system, clock or environment. It reaches the application only through `app.*` calls, and each call is
checked like a direct tool call. The [Ruby engine guide](../guides/ruby-engine.md) explains installation.

## Writes

1. One shell command or one script writes into a private draft. Its own later reads see the draft.
2. When it finishes, the draft becomes **one change set**. The policy engine decides: apply, ask a person, or refuse.
3. If it needs a person, the change set is frozen and bound to one approval. After approval exactly that set is
   applied; the command or script does not run again.
4. Applying commits the changes, their history and their events in one transaction. If something was changed in
   the meantime, the write stops with a `conflict` and does not overwrite. An edited table row is compared cell by
   cell, so a change to another cell of the row is not a conflict.
5. A delete moves the object to the trash.

A new agent writes documents in the workspace's **Shared** folder, unless an admin gives it other folders or the
workspace uses the Company preset. This limits writing, not reading. A refused write names the folders the agent may use.

A dry run returns the changes and discards them. Supported writes of a run can be reverted.

## Untrusted files

PDF and Office files, images, `sql` over files and `render` run in a [sandboxed](../../crates/sandbox/README.md)
child process with limits on memory, time and output, and no network. The server starts itself again as this
worker. On Linux it refuses to run without the kernel isolation. Scans report `needs_ocr`; there is no OCR.
