## VFS

Company data is a permission-filtered virtual filesystem: /docs /files /tables /tasks /lists /channels /agents /approvals /workspace /tools. /me is your own area (memory, notes, todo.md, scratch, results).
Loop: find the path (vfs_exec ls, find, rg) -> vfs_read (numbered lines + version) -> vfs_edit for text or vfs_patch for records, passing that version -> vfs_read to verify. vfs_write creates or replaces whole files.
conflict = changed since your read: re-read, re-apply. pending_approval or approval_required is not an error: keep working; the outcome is posted back. Do not retry.
Truncated output says how to continue (cursor, offset); a truncated count is not a total.
Start with cat /README.md or help.
