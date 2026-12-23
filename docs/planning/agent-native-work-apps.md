# Issues, Spaces and add-on apps

Status: accepted design. Phase 1b builds Issues v1, a simple CRM on ordinary Tables and script routines that can
use data ([Roadmap](../ROADMAP.md#phase-1b-daily-work)). The rest is Phase 4. Today's application has Tables,
Lists, agent tasks and Docs as separate areas; it has no Spaces, no Issues and no add-on apps.

This page owns the data model behind [pillar 7](../PRODUCT_DIRECTION.md#7-core-primitives-add-on-apps-and-no-mess):
how Lists become Issues, how planning works and what an app manifest is. The
[UI structure](ui-structure-and-agent-editing.md) owns the layout, the rules against mess and change-set review.
The [governance model](../architecture/governance-model.md) owns access and approvals.

## Decision: Issues are built from Lists

| Today | Becomes |
|---|---|
| List item | Issue |
| List status | Workflow state |
| Comment, collaborator, template | Issue comment; assignee, delegate and watchers; issue template |
| Agent task | Stays the **run**: shown in threads, on Home and on the agent's profile, no longer a top-level area |

- One issue can have many runs.
- An agent works as the issue's **delegate** and a person stays the **owner**. The run's state (working, needs you,
  done, stale) shows next to the workflow state. Only a person, or a policy that allows it, closes an issue.
- Reason: a list item already has the shape of human work, and a task is tied to the run control system. Keeping
  them apart keeps the status people own separate from the state machines own.

## Decision: planning lives in Issues

Projects, milestones, sub-issues, cycles and the roadmap are part of the Issues tool that every Space has. They are
not an add-on app and not a seventh tool, because that would put an issue in one place and its project in another.
Mockups: [projects](../ui/mockups/avok-planning-2026-12.html#projects),
[a project with milestones](../ui/mockups/avok-planning-2026-12.html#project),
[an issue with sub-issues](../ui/mockups/avok-planning-2026-12.html#issue),
[the current cycle](../ui/mockups/avok-planning-2026-12.html#cycle) and
[the roadmap](../ui/mockups/avok-planning-2026-12.html#roadmap).

| In Linear | In OpenCompany |
|---|---|
| Team | Space |
| Project | Project: lead, target date, optional brief (a Doc). It belongs to one Space and can include issues from others |
| Milestone | An ordered, dated step in one project |
| Sub-issue | An issue with a parent |
| Cycle | Cycle, switched on per Space |
| Roadmap | A view on project and milestone dates, for one Space or all of them. It stores nothing |
| Initiative | None for now. The roadmap across all Spaces covers most of it |

- Projects and milestones are part of Issues, not new core primitives. Users still can't define object kinds.
- Progress is counted from issues and never typed in. Sub-issues are not counted twice.
- Access stays per Space. Someone who can't open a Space doesn't see its issues in a shared project, and counts
  don't reveal them.
- Agents plan with the same objects as people. They suggest sub-issues, write project updates and point out dates
  that will slip. These are change sets that a person can revert.

Order: sub-issues in Issues v1, then projects and milestones, both in Phase 1b. Cycles, estimates, "blocked by" and
the roadmap follow in Phase 4.

## Work with agents

- **Mention.** Every record has a stable reference. A reader without access sees "inaccessible record".
- **Assign.** Assigning a record to an agent stores instructions, acceptance criteria and a mode (read-only or act),
  emits an event and starts or queues a run.
- **Events.** Record changes such as `issue.state_changed` and `table.row.updated` go into the one workspace event
  log. Triggers match them and start [routines](connections-events-routines.md). There are no rules per app, and a
  trigger is never consent.
- **Change sets.** Every agent edit is a change set, whether it comes from the VFS, the API, Code Mode or an agent's
  computer. Small reversible edits apply at once. Bulk edits and schema changes are proposals. A value that a person
  changed after the agent read it is never overwritten.
- **Monitors** are read-only routines on records. They propose changes and never apply them.

## Add-on apps

An app is a manifest built from the core primitives. **It never has its own storage.** A manifest declares:

- record types: tables with a locked schema, and relations;
- views from a fixed catalog: list, board, table, calendar, mail thread, record detail, timeline, form;
- [artifacts](artifacts-and-forms.md) as custom views and endpoints;
- routine templates, an agent pack, required connections, roles and the events it emits;
- approval rules on fields, for people and agents
  ([business rules](../architecture/governance-model.md#field-level-approval-rules-business-rules)).

Agents, search, approvals, change sets, revert and the event log work on app data because it is ordinary records. In
the VFS it appears under `/apps/<app>/`. An app lives at workspace level and shows views inside Spaces, for example
Deals in Sales.

- **Lifecycle.** Installing needs approval. Uninstalling archives the data. An upgrade changes the schema through the
  same governed path as any other schema change.
- **Third-party apps** are signed, declarative manifests that are reviewed before installation. Their custom views run
  in the artifact sandbox. No third-party code runs in the server.
- **Which apps, and in what order,** is in the
  [Product Direction](../PRODUCT_DIRECTION.md#7-core-primitives-add-on-apps-and-no-mess). Mail and Calendar may ship
  before the full app runtime, and use the manifest model from the start.

## Done when

- Agents do real work in Tables and Issues without any connection, and CRM installs from a manifest with no storage
  of its own.
- The same work is possible for an agent with and without a computer, with the same approvals and events.
- An agent cannot create a Space, table, field or relation without an approved proposal. What it deletes can be
  restored for 30 days.
- An agent in a group chat cannot read a record that the least-privileged person who invoked it cannot read, and
  "Why can't Ada see this?" says so.
- Nobody learns a record's title through a mention, card, VFS path, Home or notification without read access.
- CRM's Deals appear under `/apps/crm/` and in the Sales Space, and uninstalling CRM archives them.
- Agent identity and memory files are not in Docs.

## Open questions

- Whether table rows, issues and app records share one record core with fields, comments and history, or only
  references, events and change sets.
- Whether schema changes in a Personal workspace are proposals or apply at once.
- What an upgrade does with data that no longer fits the new schema: archive, quarantine or stop.
