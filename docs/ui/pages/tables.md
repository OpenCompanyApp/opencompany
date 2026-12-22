# Tables List

> Index page displaying all data tables as a card grid, with options to create and delete tables.

Status: "Direction" below follows the locked direction (aligned 2026-11-02); everything after it describes the page as it exists today.

## Direction (accepted, not implemented)

Tables is a core primitive and one of the six tools in every Space (pillar 7; [UI Structure and Agent Editing](../../planning/ui-structure-and-agent-editing.md)). Agent edits arrive as **change sets** (plan, dry-run preview, live staged edits in the agent's color, review per cell, row or all, apply, "Revert this run"; human edits win). New column types: Person/Agent, Relation, Attachment and Long-text. Creating tables, fields or relations and changing a schema are human-approved proposals. Every table has a human owner and a status. Under the governance presets, small reversible edits auto-apply as a revertible change set; in Team, bulk edits (default over ~50 rows) and schema changes are proposals; deleted rows and tables go to trash (pillar 5; [Governance Model](../../architecture/governance-model.md)). Tables gain a **form view**: a form over the table's fields with one governed submission pipeline (validation, captcha and rate limits for public forms, upload quarantine, a change set, and an untrusted `form.submitted` event); render modes are page, one question at a time, conversational intake, embed and internal (Forms v1 in Phase 2; [Artifacts and Forms](../../planning/artifacts-and-forms.md)).

See [UI Structure and Agent Editing](../../planning/ui-structure-and-agent-editing.md), [Messenger UI](../../planning/messenger-ui.md) and the [sidebar mockup](../mockups/avok-ui-2026-12.html#home). API-first (pillar 4): Inertia is frozen (no new Inertia pages or page props); new UI is built in the new Vue 3 + Reka UI client on the versioned public API and realtime stream, and old pages are deleted as it reaches parity ([API-First Client Split](../../architecture/api-first-client-split.md)).

---

## Route & Access

| Property | Value |
|----------|-------|
| **Route** | `/w/{workspace}/tables` |
| **Name** | `tables` |
| **Auth** | Required |
| **Layout** | AppLayout |

---

## Layout

```
┌──────────────────────────────────────────────────────────────────┐
│  Header (sticky, border-b)                                       │
│  ┌────────────────────────────────────────────────────────────┐  │
│  │ Tables                                      [+ New Table]  │  │
│  │ Create and manage structured data tables                   │  │
│  └────────────────────────────────────────────────────────────┘  │
│                                                                  │
│  Content (flex-1, overflow-auto, p-6)                            │
│  ┌──────────────────┐ ┌──────────────────┐ ┌────────────────┐   │
│  │ [icon] Name      │ │ [icon] Name      │ │ [icon] Name    │   │
│  │        Desc...   │ │        Desc...   │ │        Desc... │   │
│  │ ──────────────── │ │ ──────────────── │ │ ────────────── │   │
│  │ 5 columns 42 row│ │ 3 columns 18 row│ │ 8 columns 0 ro│   │
│  └──────────────────┘ └──────────────────┘ └────────────────┘   │
│  ┌──────────────────┐ ┌──────────────────┐ ┌────────────────┐   │
│  │ ...              │ │ ...              │ │ ...            │   │
│  └──────────────────┘ └──────────────────┘ └────────────────┘   │
│                                                                  │
└──────────────────────────────────────────────────────────────────┘
```

### Table Card Detail

```
┌────────────────────────────────────────────────────┐
│                                          [...menu] │  <- hover-only
│  [icon]  Table Name (hover: blue)                  │
│  10x10   Description text, up to 2 lines...        │
│                                                    │
│  ────────────────────────────────────────────────── │
│  [columns icon] 5 columns   [rows icon] 42 rows    │
└────────────────────────────────────────────────────┘
  ^-- entire card is a Link through the generated table detail route helper
```

---

## Components

| Component | Purpose |
|-----------|---------|
| `TableCreateModal` | Modal for creating a new table with name, description, icon picker, and template selection (Blank, Tasks, Contacts, Inventory) |
| `ConfirmDialog` | Shared danger confirmation dialog for table deletion |
| `Button` | Shared button component for "New Table" actions |
| `DropdownMenu` | Shared dropdown for card context menu (Delete option) |
| `Icon` | Shared Iconify wrapper using Phosphor icons (`ph:` prefix) |

---

## Features & Interactions

### Table Grid Display
- Responsive grid: 1 column on mobile, 2 on `md`, 3 on `lg`
- Cards have 1px border, hover brightens border color
- Card icon defaults to `ph:table` if no custom icon set
- Description truncated to 2 lines (`line-clamp-2`)
- Footer row shows column count and row count

### Create Table
- "New Table" button in header opens `TableCreateModal`
- Modal fields: name (required), description (optional), icon picker (8 options), template selector
- Templates: Blank, Tasks (Title/Status/Due/Assignee), Contacts (Name/Email/Company/Phone), Inventory (Item/Quantity/Price/In Stock)
- On create: `POST /api/tables`, new table prepended to list

### Delete Table
- Hover card to reveal three-dot menu (top-right, opacity transition)
- Menu contains single "Delete" option (red)
- Opens `ConfirmDialog` with danger variant
- On confirm: `DELETE /api/tables/{id}`, table removed from list

### Navigation
- Clicking a table card navigates through the generated table detail route helper (Tables Detail page)

---

## States

| State | Description |
|-------|-------------|
| **Loading** | 6 skeleton cards in a 3-column grid, each `h-32` with `animate-pulse` |
| **Empty** | Centered column: table icon in circle, "No tables yet" heading, description text, "Create Table" button |
| **Populated** | Responsive grid of table cards with metadata footers |

---

## Responsive Behavior

| Breakpoint | Changes |
|------------|---------|
| **Mobile (`<md`)** | Single-column card grid |
| **Tablet (`md`)** | 2-column card grid |
| **Desktop (`lg+`)** | 3-column card grid |

---

## API Calls

| Endpoint | Method | Trigger |
|----------|--------|---------|
| `/api/tables` | GET | `onMounted` -- fetches all tables |
| `/api/tables` | POST | Create table modal submit |
| `/api/tables/{id}` | DELETE | Confirm delete dialog |

---

## Files

| File | Purpose |
|------|---------|
| `resources/js/Pages/Tables.vue` | Page component with grid layout, loading/empty states, and CRUD orchestration |
| `resources/js/Components/tables/TableCreateModal.vue` | Create table modal with name, description, icon picker, and template options |
| `resources/js/Components/shared/ConfirmDialog.vue` | Reusable confirmation dialog |
| `resources/js/Components/shared/Button.vue` | Shared button component |
| `resources/js/Components/shared/DropdownMenu.vue` | Shared dropdown menu component |
| `resources/js/Components/shared/Icon.vue` | Iconify icon wrapper |
