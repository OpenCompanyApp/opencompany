# Connections, Events and Routines

Status: accepted design for [pillar 9](../PRODUCT_DIRECTION.md#9-connections-events-and-routines), partly built.

| Part | Today |
|---|---|
| Event log | One append-only log per workspace with position, actor, cause and depth. It feeds the [realtime stream](../architecture/realtime-stream-protocol.md) |
| Routines | Agent and script routines on a schedule or started by hand, with read-only mode, "notify only if new", history and trash. A script sees only its own context, not workspace data |
| MCP servers | Remote servers per workspace with OAuth, pinned tool definitions and approval of each tool |
| Chat channels | Telegram |
| Not built | Event and webhook triggers, Drive, mail and calendar connections, API manifests, skills, personal connections, outside agents, budgets per routine |

## The model

```
Connections ──produce──▶ Events ──match──▶ Triggers ──start──▶ Routines ──execute as──▶ Runs
                               Policy applies at every step
```

Integrations, file sync, automations, webhooks and proactive behaviour are the same thing seen from different sides:
something happens, the company decides whether and how an agent responds, and governance applies. One model gives one
place to enforce policy and one log to audit.

### 1. Connections

A connection links a workspace to an external system. It declares up to three abilities:

| Ability | Meaning | Examples |
|---|---|---|
| **Actions** | Tools for agents | MCP tools, API operations, "share file" |
| **Data** | Content shown in OpenCompany | A Drive folder in Files, a mailbox, a calendar |
| **Events** | Push, polling or none | Drive changes, new mail, a signed webhook |

**Ownership and secrets**

- A connection is **personal** (someone's own account) or **shared** (a service account). Other people's agents see a
  personal connection only when its owner grants it.
- Secrets stay in the vault and are used only by the credential broker. They never enter the model, prompts, the VFS,
  Ruby globals, logs or the disk of an agent's computer.
- One OAuth broker serves every kind of connection. It registers itself through a client metadata document, then
  through dynamic registration, and otherwise uses client details an admin entered.
- Grants per agent decide which agents may use a connection, and whether they may only read or also act.

**Deep connectors** are few, native and part of the application:

| Contract | First connectors | Where it appears |
|---|---|---|
| Storage mount | Google Drive, then OneDrive and SharePoint; later Dropbox, Box, S3, WebDAV, SFTP | A folder in Files and the VFS |
| Mailbox | Gmail, Outlook, IMAP | Agent and shared inboxes, one-time codes |
| Calendar | Google, Microsoft, CalDAV | Calendar |
| Bowerbird | CI, runs and reviews | Events, actions and approval cards ([boundary](bowerbird-boundary.md)) |

How a storage mount works, with Drive as the example:

- Names and extracted text sync through the provider's change feed. Content is fetched and cached on first read.
- Indexed text joins search and memory, labelled with its source and marked untrusted.
- Google documents appear as Markdown, CSV or text. The first version writes uploads and new files only.
- Writes go through the VFS write path, then to the provider with a check on the revision. A conflict is shown.
- Access is what the external permissions, the workspace and the agent's grants all allow.

**Generic connectors** cover the rest:

- **MCP servers.** Remote servers, per workspace. A changed tool definition needs approval again. Hints from the server
  are never trusted. Servers that run as a local program run only on an agent's computer or a
  [connected host](oc-cli-and-hosts.md), never in the web process.
- **API manifests.** A subset of OpenAPI with a fixed list of sign-in types. Agents get search and execute tools, not a
  tool per endpoint. Everything except GET needs approval by default.
- **Skills and plugins.** SKILL.md skills under `/skills`. Their scripts run only in Code Mode or on an agent's
  computer. Approval is bound to the exact content. Nothing installs itself from a public registry.
- **Inbound webhook.** A URL per connection with a signature check. Secrets come from headers, never from the URL.
- **MCP resources** appear read-only under `/connections/<name>/`.
- **Connector services** such as Activepieces, Composio, Pipedream or Zapier attach as MCP servers. They are optional.

**Outside agents.** A connection can hand a task to a coding agent that runs elsewhere, behind one
`ExternalAgentProvider` contract: launch, follow up, stop, status, and results such as a pull request, files, logs and
cost. Two routes come first: a runner for coding CLIs on an agent's computer or a connected host, and the GitHub
Copilot coding agent. Others follow as their APIs allow. Launching one sends company context outside, so the first time
per provider and repository asks. Results and status are untrusted.

### 2. Events

One durable, append-only log per workspace. An event has a namespaced type (`task.assigned`, `drive.file.changed`,
`form.submitted`), a source, a subject, an actor, an idempotency key, a payload, and the chain of events and runs that
led to it.

- **Sources:** the application itself, connections, forms, artifacts, outside agents, connected hosts, chat channels
  and time.
- **Payloads are untrusted data** in prompts.
- **Uses:** triggers, activity on Home, the audit trail, replaying a run, budgets.
- An event from outside is stored before it is acknowledged. Failed processing can be replayed. How long events are
  kept is configurable per type.

### 3. Triggers

A trigger is a schedule, an event filter (type, source, subject, field conditions), a heartbeat, an inbound message or a
manual start.

**A trigger is never consent.** It can start a run. It never approves an external action. In the Company preset, a run
started by a routine may reach only external targets an admin allowed.

### 4. Routines

A routine is a versioned piece of recurring or reactive work with a human owner. Its runs act for that owner: access is
what both the agent and the owner have.

| Field | Values |
|---|---|
| Kind | **Agent** (instructions), **script** (Ruby, no language model), **hybrid** (a script that asks the agent for judgement) |
| Triggers | One or more |
| Mode | Read-only or act |
| Output | Thread, direct message, issue, document, table or channel |
| Notify | Always, only if new, or on failure |
| Load | Debounce, combining many events into one run, concurrency limit, quiet hours |
| Limits | Budget and approval policy, never wider than the owner's access |
| History | Versions and runs |

Scripts are the cheap, predictable path for plumbing. A hybrid routine uses the model only where judgement is needed. A
heavy script can later move to a Bowerbird pipeline with the same Ruby, while the trigger and approvals stay here.

People write routines in chat ("every Monday at 9…"), save a successful task as a routine, or start from a template.
**There is no visual flow builder.**

### 5. Runs

Every routine execution is a run in the [agent runtime](../architecture/agent-runtime.md), with the chain of events that
started it.

### 6. Policy

Policy applies to connection grants, accepted events, triggers, the start of a routine and every tool call. See the
[governance model](../architecture/governance-model.md).

## Proactive behaviour is configuration

| Behaviour | How it is built |
|---|---|
| Heartbeat | Scheduled, read-only agent routine that reports only what is new |
| Monitor | Event-triggered, read-only agent routine |
| Daily brief | Scheduled agent routine that posts to a thread |
| Follow-up | Message-triggered routine in threads a person started, with a limit on unanswered messages |
| File intake | A changed file starts a hybrid routine that extracts, classifies and creates a record |

## Loop protection

Every event and run carries its cause and depth, and a chain stops at a maximum depth. Rate limits per routine and
connection, a queue for failed events and a kill switch per routine, agent and workspace come with the triggers.

## Phasing

| Phase | Work |
|---|---|
| 1 | Routines written in chat, MCP directory, Google Drive |
| 1b | Script routines that use tables, issues and documents under the owner's access |
| 2 | Inbound webhooks, Gmail and the agent inbox, record-change events, hybrid routines, API manifests, skills and plugin import, first outside agents |
| 3 | Budgets, quiet hours, follow-up limits, save a task as a routine, OneDrive and SharePoint, calendars, MCP resources, more storage, host events, the Bowerbird connection, more outside agents |
| 5 | OpenCompany as an MCP server, MCP Apps as cards, A2A Agent Cards |

## Open questions

- Whether each kind of connection is personal or shared by default.
- Whether a connector service ships in the default `compose.yaml`.
- How long events are kept by default, and what that costs on a self-hosted server.
