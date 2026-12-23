# UI Structure and Agent Editing

Status: accepted design. The web client in `clients/web` exists and follows part of it. The binding summary is in
the [Product Direction](../PRODUCT_DIRECTION.md), pillars 4 and 7.
Mockups: [Home and the rail](../ui/mockups/avok-ui-2026-12.html#home),
[primitives and apps](../ui/mockups/avok-ui-2026-12.html#blocks) and the
[table](../ui/mockups/avok-table-2026-12.html), which is the reference for the [visual style](#7-visual-style).
Related: [Messenger](messenger-ui.md), [Issues, Spaces and apps](agent-native-work-apps.md),
[One API for every client](../architecture/api-first-client-split.md).

Three goals:

1. The UI matches the messenger-first direction.
2. Agents can edit structured data (tables, issues, docs) in a way humans can watch, review and undo.
3. OpenCompany avoids Notion's "big mess": it is structured by default and easy to keep tidy.

## 1. Where the web client is today

The web client is a Vue 3 and Reka UI single-page app on the versioned API and the realtime stream. It opens on Chat.
It has areas for chat, tasks, approvals, documents, files, tables, lists, calendar, routines, the organisation,
activity, integrations and settings. Compared with this design it still lacks:

- Home, Spaces, the context pane and one short rail;
- review of an agent's changes in a table, issue or document, and a button to revert a run (the API can revert one);
- relation and long-text columns, server-side filtering, and a grid that stays fast with thousands of rows;
- collaborative editing of documents.

## 2. Anti-mess information architecture

Tools where everything is a free-form page become a mess within a year. Fixed objects, one level of containers and
typed fields prevent that.

**Rules for OpenCompany:**

1. **A fixed set of object types**:
   - Thread (conversation)
   - Issue
   - Table and Record
   - Doc
   - File
   - Artifact
   - Routine
   - Agent
   - Person

   No generic "page" and no user-defined object kinds. Docs are not containers.
2. **One level of containers.** Workspace → **Spaces** (teams or projects, flat, never nested) →
   objects. Every object belongs to exactly one Space or to the workspace. Files keep folders, because
   they mirror real file systems and mounts such as Drive. Docs are flat within a Space and organized
   by typed properties and collections, not by a page tree.
3. **Typed everything.**
   - Docs have a type from templates: Spec, Policy, Meeting notes, Wiki and others, with
     properties.
   - Tables have person and attachment columns today. They gain relations (to records, issues and docs) and
     long text. Formulas come later.
   - Embedding means linking to the canonical object, never copying it.
4. **Owner, status and review are required.**
   - Every Doc, Table and Issue has a human owner and a status (draft / current / archived).
   - Docs have a review date. A stale sweep, which agents can propose, flags expired items.
   - Archived items leave search and agent context and redirect to their replacement.
5. **Governed creation.**
   - Within policy, agents can create records, issues and doc drafts freely.
   - Creating Spaces, Tables, fields or relations and changing a schema is always a proposal that a person
     approves. A delete goes to the trash and follows the preset.
6. **System files are not content.** Agent identity, instructions and memory live on the agent
   profile and under the VFS `/agents` mount, not in the Docs tree.
7. **One concept per job.** These merges and removals end the overlaps:

   | Today | Becomes |
   |---|---|
   | Lists | Issues |
   | Tasks (agent runs) | Runs, shown in threads, the activity feed and the agent profile. No longer a top-level area |
   | Activity | Home and the activity feed |
   | Org | Team: a people and agents directory with manager relations |
   | Files, chat attachments and document attachments | One Files store; attachments are Files |
   | Calendar | The Calendar add-on app over calendar connections, plus an agenda on Home |

## 3. Navigation and layout

**Top level** (one rail, plus search and the command palette):

| Area | Contents |
|---|---|
| **Home** | Needs you (approvals, questions, takeovers), then results, then FYI. The daily brief lands here. Not called Inbox, to avoid confusion with Mail and agent inboxes |
| **Chats** | DMs with agents and people, group chats, channels. Sections, unread counts, mentions, threads |
| **Spaces** | Each Space holds Issues, Tables, Docs, Files, Artifacts and Routines |
| **Team** | People and agents; agent profiles (identity, memory, grants, computer, routines, budget, runs) |
| **Admin** | Connections, policies, members, billing |

**Three-pane layout:** rail | main | context pane (resizable, collapsible).

- **Chat-first.** The main pane is a conversation. The context pane shows:
  - the **object** the conversation is about (table, issue, doc or file);
  - the agent's **computer** (live screen, takeover and hand-back; only for agents that have one);
  - the **run** (plan checklist, activity and change set);
  - thread **details** (members, routines, files).
- **Object-first.** The main pane is the object, such as a full table. The context pane is the
  **agent panel**: a chat with an agent scoped to that object and the current selection.
- **Same components in both.** Opening an object from a chat card or opening chat from an object
  gives the same layout with the panes swapped.
- **Mobile.** Cards open full-screen sheets, and the computer opens full screen. Home is the home
  screen.

## 4. Agentic editing of tables (and issues and docs)

**Platform primitive: change sets.** Every agent edit to structured data produces a **change set**.
A change set is a first-class object holding items (old and new values per cell, field or text
range), the run that produced it, its status and its policy decision. This applies to edits made
through the VFS, the API and mruby alike.

**Flow:**

1. **Ask.** In a chat, or in the agent panel of an open table. The agent receives the current
   selection (rows, columns or a filter) as context.
2. **Plan, for bulk or structural work.**
   - A plan card states the scope ("update 214 rows in Leads: set Status from X to Y"), shows a
     **dry-run preview** of about 10 sample rows old→new, and estimates the cost.
   - The human approves, edits the plan or cancels.
3. **Live staging.**
   - Edits stream into the change set and appear in the grid immediately, highlighted in the agent's
     color.
   - A presence chip shows progress ("Ada · editing row 12 of 214"), using the same presence system
     as humans, with a timeout so a crashed run shows as stale.
4. **Review.**
   - Filter to "changed only". Hover a cell to see old→new.
   - Accept or reject per cell, per row or all at once.
5. **Apply.**
   - Applied changes are committed with person-or-agent attribution and a run link in the record
     history.
   - **"Revert this run"** undoes the whole run in one action, at any time, as long as the affected
     cells have not changed since.
6. **Policy thresholds.**
   - Small edits within the agent's grants can auto-apply, but they still form one revertible batch.
   - Bulk edits over about 50 rows are proposals in Team and Company, and so are schema changes.
   - A delete goes to a 30-day trash. It applies at once in Personal and Team and is a proposal in Company.
   - Thresholds are set per Space and per agent.
7. **Human edits win.**
   - An agent never overwrites a cell a human changed after the agent read it.
   - Conflicts show up in review rather than being resolved by last write wins.

**Issues** use the same model for field changes. The agent works as the issue's **delegate** while a
human stays the owner.

**Docs** use collaborative editing (for example Yjs), with the agent as a collaborator writing in
**suggestion mode** (tracked changes, accept or reject). One canonical stored format (structured editor JSON) has a
Markdown projection for the VFS. Every save already checks the version it was based on.

**Still needed:** agent presence, record history with actor and run in the client, a virtualized grid, a row detail
pane, the new column types and an API to review change sets.

## 5. Messenger details

- **Team messenger, not an assistant.**
  - Sections (Agents, People, Groups, Channels), unread counts, mentions and reply threads.
  - Agents carry an "Agent" label and their own avatar. The word "Assistant" is dropped.
- **Typed run activity.**
  - Activity types: thought (collapsed), action, needs input, result, error.
  - A live plan checklist and states (working, needs you, done, stale).
  - Stop and redirect on every run; stopping says what was already done.
  - Delivered over the realtime stream, not polling.
- **Approvals.**
  - Approvals appear inline at the point in the run where they were raised. Each shows what will
    happen (rendered from the arguments), why, the source, an untrusted-content flag and a run link.
  - Options are allow once, this run, always within scope, or deny. An admin-locked "ask first"
    always wins.
  - Approvals and secret requests go only to the responsible human's DM or Home, never to group
    chats.
  - Remembered approvals must stick, to avoid approval fatigue.
- **Notifications.** Notify only when a human is needed. Desktop first, then mobile after a delay.
  The daily brief, then quiet.

## 6. Build approach

The web client uses semantic design tokens and shared wrapper components, with dark mode through the tokens. The
[desktop app](native-client.md) follows the same structure. Build order:

1. Shell and Chats, Home, typed run activity, inline approvals.
2. Context pane with object views and change sets for Tables.
3. Agent panel on objects, Issues and Docs suggestion mode.
4. Computer pane (Phase 2), Spaces and the rules in section 2.

## 7. Visual style

References: the [table mockup](../ui/mockups/avok-table-2026-12.html) and the
[other screens](../ui/mockups/avok-ui-2026-12.html). The rules hold for the desktop app and the web app.

**Quiet by default**

- **Colour means something.** The agent's colour marks what an agent changed. The accent marks the
  selection, what needs you, and the one main action. Small tints mark a status. Everything else is
  text on the background.
- **Hairlines instead of boxes.** Rows and panes are divided by one thin line. A card is used only
  when the reader must decide something or can undo something.
- **One main button per view.** Other actions are outlined.
- **One step at a time.** A chat shows the current state of a run (plan, working, done), not a stack
  of cards for every stage.
- **Few badges.** Only "needs you" gets a filled counter. Unread counts are plain numbers. An
  agent's current task and its computer are shown on hover and on its page, not in the rail.
- **Icons from one line set.** No emoji as interface icons, no coloured stripes on cards.
- **Two text sizes and two weights** within a screen. Hierarchy comes from place and muted text.
- Plain sentences: "Send 23 emails?" rather than labels joined with dots.

**One layout, two skins.** Both clients share structure, wording and behaviour:

| | Desktop (Rune) | Web |
|---|---|---|
| Colours | The Omarchy theme, live. Elsewhere, Avok's own light and dark | Avok light and dark |
| Font | The desktop's font on Omarchy | Lexend |
| Corners | The desktop's, square on Omarchy | Rounded |
| Rows | Tighter | Taller |

**The rail** collapses to icons when an object is open: Home, Chats, active agents, the Space's tools,
Team and Admin. Groups in the full rail can be folded away.

**Tables**

- Columns have names and types, not letters. Agents, filters and forms refer to a field, not to a cell
  address.
- A formula belongs to a column.
- The line above the grid shows the selected field and value, with the earlier value after a change.
- Selecting amounts shows a sum per currency and one converted sum.
- An agent's changes are tinted in the grid and listed beside it with the old value, and one button
  reverts the run.

## Open questions

- Whether the desktop app opens loose CSV files. Proposed: no. Avok imports CSV, so every table is
  shared and governed.
- Collaboration engine for Docs (Yjs with Hocuspocus versus alternatives) and the canonical document
  format.
- Change-set auto-apply thresholds per Space.

## Appendix A: the sidebar (accepted)

Mockup: [Home and the rail](../ui/mockups/avok-ui-2026-12.html#home). The full rail is
260px wide. Sections, top to bottom:

1. **Workspace switcher**, a new-chat button, and search (⌘K).
2. **Home**, with a "N need you" badge.
3. **Pinned:** any thread, table, issue or doc. Pins are per person and are the only way an object
   appears at the top level of the rail.
4. **Agents:** opening one starts a DM. Each row shows a status dot (working, needs you, idle,
   paused), the current task while the agent works, unread counts, and 🖥 when the agent has its own
   computer. The rail shows about 5 recent or unread agents; the rest are in Team and ⌘K.
5. **People:** presence and unread counts, about 5 recent.
6. **Groups and channels:** group chats can mix agents and people.
7. **Apps:** installed add-ons such as Mail, CRM, Calendar and Helpdesk, with counts.
8. **Spaces:** flat. Each expands to Issues, Tables, Docs, Files, Artifacts and Routines, plus scoped
   app views such as Deals.
9. **Footer:** Team, Admin, and the user menu.

The [visual style](#7-visual-style) simplifies these rows: the current task and the computer
mark move to hover and the agent's page, and only "needs you" has a filled counter.

Every section can be collapsed and reordered per user. Spaces the user isn't a member of are hidden.
On mobile, a bottom bar holds Home, Chats, Spaces and Team.

## Appendix B: core primitives and add-on apps (accepted)

- **Core primitives, always on:** Threads, Issues, Tables and Records, Docs, Files, Artifacts,
  Routines, Agents and People. Artifacts are the only code-bearing primitive
  ([Artifacts and Forms](artifacts-and-forms.md)).
- **Apps, optional and per workspace:** Mail, CRM, Calendar, Helpdesk, Recruiting, Invoices, and
  third-party apps later.
- **An app manifest declares:**
  - record types (schema-locked tables with relations);
  - views from a fixed catalog: list, board/pipeline, table, calendar, mail thread, record detail,
    timeline, form;
  - artifacts, which act as the app's custom views and endpoints;
  - routine templates;
  - an agent pack;
  - required connections;
  - roles;
  - the events it emits.
- **Apps never bring their own storage.** Agents, search, approvals, change sets, revert and the event
  log work on app data automatically. App data appears in the VFS under `/apps/<app>/…`.
- **Placement:** apps live at workspace level and can show scoped views inside Spaces.
- **Lifecycle:** uninstalling archives the data, and upgrades migrate the schema.
- **First-party order:** Mail (Phase 2, doubles as the agent inbox), Calendar (Phase 3), CRM
  (Phase 4), then Helpdesk, Recruiting and Invoices.
- **Third-party apps** come only as signed, declarative manifests reviewed before install. Their
  custom views are interactive artifacts on the MCP Apps bridge.
