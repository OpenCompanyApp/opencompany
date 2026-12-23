# Documents, files and calendar

Three domains in `apps/avok/src/domains` serve the API, the agent tools and the VFS from the same code. Each
operation resolves the caller's current access. For an agent that includes the person it acts for.

## Documents

`Documents::for_agent` takes an authorized workspace scope, the agent and the person it represents. Create it for
each operation, so it sees current grants. The runtime applies tool policy before it calls the domain.

- A document is checked together with its parent folders: folder grants and denies for agents, inherited sharing
  for everyone. Moving or trashing a folder also checks what is inside it.
- Identity and memory files are changed through their own APIs, not as documents.
- `edit` and `restore_version` compare the caller's version token under the write lock. HTTP answers `412` for a
  stale token and `428` for a missing one.
- Trash is atomic for a folder and its contents. Restore needs an active parent the caller may write to. Permanent
  deletion of documents is not exposed yet.
- The web editor stores HTML; agents and the VFS usually write Markdown. Both are kept as written.
- Search asks the memory index for ranked documents, filters them through the current policy, and falls back to a
  literal title and body search.

## Files

- `workspace_files` holds names and folders. `workspace_file_versions` holds the revisions. Bytes never
  change after they are stored, and renames touch metadata only.
- Chat and document attachments use the same storage and quota, but do not show up in Files. Access to an
  attachment follows its channel or document.
- Replacing a file compares the SHA-256 the caller last read with the current bytes.
- Trash keeps the bytes. A manual purge claims the items first, so a storage error can be retried and never
  leaves half a restore. See [Workspace trash](api-v1-conventions.md#workspace-trash).

A workspace can store files on the local disk or in S3. SFTP settings can be saved, but connecting to SFTP is not
supported. Disk credentials are encrypted.

| Environment variable | Default | Meaning |
|---|---|---|
| `FILES_MAX_UPLOAD_BYTES` | 100 MiB, also the maximum | Largest single upload |
| `FILES_WORKSPACE_QUOTA_BYTES` | 10 GiB | Files, stored revisions, trash and attachments per workspace |
| `FILES_S3_ENDPOINTS` | empty | Comma-separated S3-compatible endpoints that workspaces may use. AWS S3 needs no entry. |

## Calendar

Times are stored in UTC. Reading events for a period expands recurring events, for up to 366 days. Recurrence and
ICS live in `crates/calendar`.

`/cal/{token}.ics` is a personal feed. It works as long as the subscription and the owner's membership exist, so
treat the URL as a secret. Importing a remote ICS file uses the public-only network client and checks every
redirect.
