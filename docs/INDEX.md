# Documentation

Start with [Current state](CURRENT_STATE.md) for what works, the [Roadmap](ROADMAP.md) for what comes next and the
[Product direction](PRODUCT_DIRECTION.md) for the decisions behind it. To install or develop, start with the
[README](../README.md). The [contribution guide](../CONTRIBUTING.md) and [AGENTS.md](../AGENTS.md) hold the rules for
changes.

When documents disagree, the code wins for what exists and the Product direction wins for what we want.

## How it works today: `architecture/`

| Document | About |
|---|---|
| [One API for every client](architecture/api-first-client-split.md) | Which clients exist and the rules they share |
| [API conventions](architecture/api-v1-conventions.md) | URLs, errors, paging, versions, idempotency and trash in `/api/v1` |
| [Realtime stream](architecture/realtime-stream-protocol.md) | Live updates over WebSocket and SSE |
| [Governance model](architecture/governance-model.md) | Roles, presets, approvals and access: the full design, with what is built |
| [Agent runtime](architecture/agent-runtime.md) | How a run is queued, retried and stopped, and how models are called |
| [Virtual file system and Code Mode](architecture/vfs.md) | How agents read and change company data |
| [Documents, files and calendar](architecture/content-domains.md) | Rules of these three areas |
| [Database schema](architecture/database-schema.md) | Which tables exist and what they hold |
| [Deep links](architecture/deep-links.md) | Every link the server creates and where it opens |
| [Technology decisions](architecture/technology-decisions.md) | What we use and who owns what |

## How to: `guides/`

| Document | About |
|---|---|
| [Self-hosting](../README.md#self-hosting-avok) | Install, upgrade, back up and configure |
| [Testing](guides/testing.md) | Running the tests and the agent scenarios |
| [Ruby engine](guides/ruby-engine.md) | Installing the program that runs scripts |

## What we plan: `planning/`

These designs are accepted. They describe the target, and each one starts with what is already there.

| Document | About |
|---|---|
| [UI structure and agent editing](planning/ui-structure-and-agent-editing.md) | Layout, navigation, reviewing an agent's changes, visual style |
| [Messenger](planning/messenger-ui.md) | Home, chats, cards and approvals |
| [Native clients](planning/native-client.md) | Desktop and mobile apps |
| [Issues, Spaces and add-on apps](planning/agent-native-work-apps.md) | Issues from Lists, projects, and what an app is |
| [Agents without a computer](planning/computerless-tier.md) | What comes next in the virtual file system |
| [Computer provider contract](planning/computer-provider-contract.md) | Optional computers for agents |
| [CLI and connected hosts](planning/oc-cli-and-hosts.md) | The `oc` command and connecting your own machine |
| [Agent primitives](planning/agent-primitives-catalog.md) | Vault, secure forms, takeover, budgets and other shared features |
| [Connections, events and routines](planning/connections-events-routines.md) | Outside systems, triggers and recurring work |
| [Artifacts and forms](planning/artifacts-and-forms.md) | Pages, small tools and forms that agents build |
| [Data sovereignty](planning/data-sovereignty.md) | Export, backup and moving your data |
| [OpenCompany Cloud](planning/opencompany-cloud.md) | What the hosted version may and may not do |
| [Bowerbird boundary](planning/bowerbird-boundary.md) | How OpenCompany and Bowerbird work together |
| [Example flows](planning/example-flows.md) | Stories that show the parts together |

## Mockups: `ui/mockups/`

Open these HTML files in a browser: the [main screens](ui/mockups/avok-ui-2026-12.html), a
[table with an agent's changes](ui/mockups/avok-table-2026-12.html) and
[planning in Issues](ui/mockups/avok-planning-2026-12.html). "Avok" in the mockups is the planned product name.
