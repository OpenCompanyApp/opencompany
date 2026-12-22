# Documents

> Collaborative document management with a sidebar tree, rich viewer, version history, comments, and file attachments.

Status: "Direction" below follows the locked direction (aligned 2026-11-02); everything after it describes the page as it exists today.

## Direction (accepted, not implemented)

Docs become **typed and governed** (pillar 7; [UI Structure and Agent Editing](../../planning/ui-structure-and-agent-editing.md)): flat within a Space (no page tree; Docs are not containers), a template type (Spec, Policy, Meeting notes, Wiki and others) with properties, a human owner, a status (draft / current / archived) and a review date with a stale sweep. Archived docs leave search and agent context and redirect. Agents edit in collaborative **suggestion mode** (tracked changes, accept or reject), with one canonical stored format, a markdown projection for the VFS, and a version check on every save (fixing today's silent-overwrite bug). **Agent system files (identity, memory) move out of Docs** to the agent profile and the VFS `/agents` mount. **Deletes are reversible:** deleted docs move to trash for 30 days, then purge. Depending on the preset, the trash move auto-applies (Personal, Team) or is a proposal (Company), and purge needs approval (Team) or two approvers (Company) (pillar 5; [Governance Model](../../architecture/governance-model.md)). Access is set by Space membership; there are no per-document ACLs, and a single doc can be shared with a guest only as an explicit exception.

See [UI Structure and Agent Editing](../../planning/ui-structure-and-agent-editing.md), [Messenger UI](../../planning/messenger-ui.md) and the [sidebar mockup](../mockups/avok-ui-2026-12.html#home). API-first (pillar 4): Inertia is frozen (no new Inertia pages or page props); new UI is built in the new Vue 3 + Reka UI client on the versioned public API and realtime stream, and old pages are deleted as it reaches parity ([API-First Client Split](../../architecture/api-first-client-split.md)).

---

## Route & Access

| Property | Value |
|----------|-------|
| **Route** | `/w/{workspace}/docs` |
| **Name** | `docs` |
| **Auth** | Required |
| **Layout** | AppLayout |

---

## Layout

```
+--------------------------------------------------------------------+
| Mobile Toolbar (md:hidden)                                         |
| [Docs] Selected doc title          [Attachments] [Comments]        |
+------------+-------------------------------------------------------+
|            |                                                       |
| DocList    |  DocViewer                                             |
| (w-72)     |  ┌─────────────────────────────────────────────┐      |
|            |  │ DocViewerHeader                              │      |
| ┌────────┐ |  │ title, author, updated, star/pin/lock       │      |
| │ Search │ |  ├─────────────────────────────────────────────┤      |
| ├────────┤ |  │ Toolbar (when editing)                      │      |
| │ Doc    │ |  │ bold, italic, underline, headings, insert   │      |
| │ Tree   │ |  ├─────────────────────────────────────────────┤      |
| │ Items  │ |  │                                             │      |
| │        │ |  │ TipTapEditor                                │      |
| │  Folder│ |  │ (rendered markdown / editable content)      │      |
| │   Doc  │ |  │                                             │      |
| │   Doc  │ |  │                                             │      |
| │  Folder│ |  ├─────────────────────────────────────────────┤      |
| │   Doc  │ |  │ Footer: word count, chars, read time        │      |
| └────────┘ |  └─────────────────────────────────────────────┘      |
|            |                                                       |
+------------+---+---------------------------------------------------+
                 | Version History / Attachments / Comments Sidebar   |
                 | (w-80, slide-left transition, toggled on demand)   |
                 +---------------------------------------------------+

Floating Actions (desktop, bottom-right):
  [Attachments FAB]  [Comments FAB]
```

---

## Components

| Component | Path | Purpose |
|-----------|------|---------|
| `DocList` | `Components/docs/DocList.vue` | Sidebar with search, document/folder tree, create dropdown |
| `DocTreeItem` | `Components/docs/DocTreeItem.vue` | Recursive tree row for each document/folder |
| `DocTreeItemRow` | `Components/docs/doc-tree/DocTreeItemRow.vue` | Inner row rendering for tree items |
| `DocViewer` | `Components/docs/DocViewer.vue` | Main document viewer with header, toolbar, content, TOC, footer |
| `DocViewerHeader` | `Components/docs/doc-viewer/DocViewerHeader.vue` | Title, author, timestamps, star/pin/lock, edit/share actions |
| `TipTapEditor` | `Components/docs/TipTapEditor.vue` | Rich document content editor/viewer with slash commands and bubble menu |
| `CodeBlock` | `Components/docs/doc-viewer/CodeBlock.vue` | Syntax-highlighted code blocks within documents |
| `CommentThread` | `Components/docs/CommentThread.vue` | Single comment with reply form, resolve/unresolve, delete |
| `DocumentDiffViewer` | `Components/docs/DocumentDiffViewer.vue` | Fullscreen modal for side-by-side version comparison |
| `DocumentAttachments` | `Components/docs/DocumentAttachments.vue` | Attachment sidebar with drag-and-drop upload, file list |
| `DocItem` | `Components/docs/DocItem.vue` | Alternative document list item rendering |

---

## Features & Interactions

### Document Tree Sidebar
- **Search**: filters documents by title or author name in real time
- **Create dropdown**: "New Document" and "New Folder" options via `DropdownMenu`
- **Tree structure**: documents nested under folders via `parentId`, rendered recursively by `DocTreeItem`
- **Selection**: clicking a document loads it in the viewer; unsaved-change guard shows a confirm dialog
- **Stats**: header shows document count and folder count

### Document Viewing & Editing
- **View mode**: renders document content through `DocViewer` and the embedded `TipTapEditor`
- **Edit mode**: triggered from header, shows a rich formatting toolbar (bold, italic, underline, strikethrough, code, headings, links, images, tables, code blocks, quotes, dividers)
- **Save/Cancel**: save button disabled until changes detected; cancel discards edits
- **Footer stats**: word count, character count, estimated read time

### Version History
- **Panel**: right sidebar (w-80) listing all versions with author avatar, date, change description
- **Compare**: opens `DocumentDiffViewer` modal with side-by-side LCS-based diff, line numbers, addition/deletion stats
- **Restore**: restores a previous version (creates a snapshot of current state first), requires confirm dialog
- **API calls**: `fetchDocumentVersions`, `restoreDocumentVersion`

### Comments
- **Sidebar**: right panel (w-80) with comment list and add-comment form (textarea + submit button)
- **Threads**: each `CommentThread` supports reply, resolve/unresolve, and delete actions
- **Resolved state**: resolved comments show strikethrough text and a green badge
- **API calls**: `fetchDocumentComments`, `addDocumentComment`, `updateDocumentComment`, `deleteDocumentComment`

### Attachments
- **Sidebar**: right panel (w-80) with drag-and-drop upload zone (10MB limit) and file list
- **File display**: icon colored by MIME type, file name, size, date, download/delete actions on hover
- **Upload progress**: overlay spinner while uploading
- **API calls**: `fetchDocumentAttachments`, `uploadDocumentAttachment`, `deleteDocumentAttachment`

### Real-time Updates
- Subscribes to `document:comment:new` and `document:updated` events via `useRealtime`
- Automatically refreshes comments, versions, or documents when events arrive for the selected document

---

## States

| State | Description |
|-------|-------------|
| **Empty (no documents)** | DocList shows centered icon, "No documents yet" message, and a "Create document" button |
| **Empty (search no results)** | Magnifying glass icon, "No results" message with "Clear search" link |
| **No document selected** | DocViewer shows dashed file icon and "No document selected" message |
| **Loading** | DocList shows 5 skeleton rows; DocViewer shows full skeleton (header + content placeholders) |
| **Editing** | Toolbar slides down with formatting actions; save/cancel buttons appear; auto-save indicator |
| **Saving** | Spinner icon in toolbar with "Saving..." text; save button disabled |
| **No versions** | Version history panel shows "No version history yet" centered text |
| **No comments** | Comments panel shows "No comments yet" centered text |
| **No attachments** | Attachments panel shows "No attachments yet" centered text |

---

## Responsive Behavior

| Breakpoint | Changes |
|------------|---------|
| **Desktop (md+)** | DocList sidebar always visible at w-72; viewer fills remaining space; floating action buttons (bottom-right) for attachments/comments |
| **Mobile (<md)** | Mobile toolbar at top with doc-list toggle, title, attachment/comment buttons; DocList becomes full-screen overlay (fixed inset-0 z-30); Version/attachment/comment sidebars take full screen |

---

## Files

| File | Purpose |
|------|---------|
| `resources/js/Pages/Docs.vue` | Page component with layout orchestration and API integration |
| `resources/js/Components/docs/DocList.vue` | Document tree sidebar |
| `resources/js/Components/docs/DocTreeItem.vue` | Recursive tree item |
| `resources/js/Components/docs/doc-tree/DocTreeItemRow.vue` | Tree item row |
| `resources/js/Components/docs/DocViewer.vue` | Main document viewer |
| `resources/js/Components/docs/doc-viewer/DocViewerHeader.vue` | Viewer header bar |
| `resources/js/Components/docs/TipTapEditor.vue` | Viewer/editor content area |
| `resources/js/Components/docs/doc-viewer/CodeBlock.vue` | Code block rendering |
| `resources/js/Components/docs/CommentThread.vue` | Comment with replies |
| `resources/js/Components/docs/DocumentDiffViewer.vue` | Version diff modal |
| `resources/js/Components/docs/DocumentAttachments.vue` | Attachment management sidebar |
| `resources/js/Components/docs/DocItem.vue` | Document list item |
| `resources/js/composables/useApi.ts` | API composable (document CRUD, comments, versions, attachments) |
| `resources/js/composables/useRealtime.ts` | Real-time event subscriptions |
