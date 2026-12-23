# Roadmap

What we build next, in order. The [Product Direction](PRODUCT_DIRECTION.md) owns the decisions and the phases, and
[Current State](CURRENT_STATE.md) says what exists. Nothing here is a claim about today, and there are no dates.

## Order

1. **Foundation (Phase 0).** Security work always comes before new features.
2. **Native desktop client**, with the messenger it needs (Phase 1).
3. **Daily work (Phase 1b):** Issues, a simple CRM and routines that can use data.
4. **The rest of Phase 1, then Phases 2 to 5.** Phases may overlap.

Two rules hold in every phase: the product works fully for agents without a computer, and self-hosting stays complete.

## Phase 0: foundation

The policy engine, fixed roles and presets, the event log, the run control system, the governed VFS, Ruby Code Mode,
workspace trash, scoped access tokens, device sign-in and CI are in place. Left:

- security review and hardening;
- sign-in for hosts through the API ([CLI and hosts](planning/oc-cli-and-hosts.md));
- settings screens for member roles, the governance preset and personal access tokens;
- the design of the `.ocarchive` format, and a CI check that blocks telemetry and remote switches
  ([data sovereignty](planning/data-sovereignty.md));
- a separate origin for user content, which artifacts need ([artifacts](planning/artifacts-and-forms.md)).

**Done when** the security review is finished, and public claims match Current State.

## Phase 1: messenger and native desktop

Design: [native clients](planning/native-client.md), [messenger](planning/messenger-ui.md),
[UI structure](planning/ui-structure-and-agent-editing.md).

- **Desktop app** on a shared Rust client core. The first version, on Linux, covers sign-in, chat, watching an agent
  change a table, and approving or undoing it. The web client stays the complete browser client.
- **Home**, one rail and three panes. Reply threads, mentions and unread counts.
- **Runs and approvals in the conversation**, with one-tap answers on every device and "revert this run".
- **Routines written in chat.**
- **Google Drive** in Files and the VFS.
- **Artifacts:** Pages and interactive artifacts inside the workspace, with live preview and versions.
- **`oc`**, the first version of the command-line client, with `oc mcp serve`.
- **Downloads** for every kind of object.
- **Push notifications** for approvals and mentions.

**Done when** a team can do a full day's work with agents from chat, including Drive files.

## Phase 1b: daily work

Design: [Issues, Spaces and apps](planning/agent-native-work-apps.md). It starts after the first desktop version, because
daily use shows what is missing.

- **Issues:** number, status, priority, labels, assignee (person or agent), parent, due date and comments, as a list and
  a board. Lists become Issues first.
- **Projects and milestones**, right after, as part of Issues.
- **Import from Linear**, keeping old identifiers findable.
- **Simple CRM:** linked tables for companies, contacts and deals, with a pipeline view and amounts per currency. It uses
  ordinary Tables. The CRM app in Phase 4 adopts these tables.
- **Script routines with data access:** a script that works in chat can run as a routine with the same functions.
- **Tables and Issues in the desktop app.**

**Done when** we run our own company on it, without a separate issue tracker or CRM.

## Phase 2: computers

Design: [computer contract](planning/computer-provider-contract.md), [agent primitives](planning/agent-primitives-catalog.md),
[agents without a computer](planning/computerless-tier.md).

- **One optional computer per agent**, through one provider contract. Local Docker and boat come first. Shell, files,
  browser, and take over and hand back. Company data reaches the computer only through the VFS.
- **Vault and secure forms**, an egress allowlist, a compute cap, and the hard rules against moving money and changing
  passwords.
- **Connected hosts:** your own machine, connected outbound only.
- **Mail:** Gmail, the agent inbox, and the Mail app.
- **Inbound webhooks, hybrid routines, API manifests, skills and plugin import.**
- **Artifact endpoints and forms.**
- **Outside coding agents**, first through a runner on a computer or host and the GitHub Copilot coding agent.
- **Workspace archive:** export and import, plus backup and restore for self-hosters.

**Done when** an agent finishes a task with a browser and a shell on its own computer, with takeover and approvals, and
agents without a computer are unaffected.

## Phase 3: governance

Design: [governance model](architecture/governance-model.md).

- Approver policies, budgets that pause work, a kill switch, run replay and audit export.
- The full list of things no approval can unlock.
- Learned exceptions, batched approvals, approvals that do not block the run, and the autonomy slider.
- Password manager connectors.
- Heartbeats, monitors and daily briefs. Save a task as a routine.
- OneDrive, SharePoint and calendars, and the Calendar app.
- Publishing artifacts and forms outside the workspace, with one list of everything published and a way to stop it.
- Local MCP servers and events on connected hosts.
- Encrypted backups to your own storage, and a Git mirror.
- The [Bowerbird](planning/bowerbird-boundary.md) connection and more outside agents.

**Done when** an admin can answer "who allowed what, at what cost" for any agent action.

## Phase 4: work apps

Design: [Issues, Spaces and apps](planning/agent-native-work-apps.md).

- Change sets with review for every object, and suggestion mode in documents.
- Spaces, with access per Space.
- Record events that start routines.
- The app runtime, with CRM as the first app. The [catalog](PRODUCT_DIRECTION.md#7-core-primitives-add-on-apps-and-no-mess)
  lists the next ones.
- Cycles, estimates and the roadmap view in Issues.
- Artifacts as custom views in apps.

**Done when** agents do real work in Tables and Issues without connections, and CRM installs from a manifest with no
storage of its own.

## Phase 5: Cloud

Design: [OpenCompany Cloud](planning/opencompany-cloud.md).

- Hosted OpenCompany with managed computers, and no feature that self-hosters lack.
- Moving between Cloud and self-hosting in both directions.
- OpenCompany as an MCP server, MCP Apps as cards, and A2A Agent Cards.
- Custom domains, and payments in forms and artifacts.

## Not in a phase yet

- Memory consolidation and decay.
- More storage, mail and import connectors: Dropbox, Box, S3, WebDAV, SFTP, Outlook, IMAP, Notion, Confluence.
- A workspace setting that sends nothing to outside models.

## Not planned

A visual flow builder, integration packages per app, a general plugin runtime, agent behaviour modes, and permissions per
document.
