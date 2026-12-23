# Agent Primitives Catalog

Status: accepted product requirements for pillar 6 of the [Product Direction](../PRODUCT_DIRECTION.md). Few of
them are built. Today's application has pause, resume and cancel for agent tasks, approval cards, a trash,
scheduled routines and agent memory. See [Current State](../CURRENT_STATE.md).

These are the small, reusable features that make an always-on agent safe and pleasant to work with. OpenCompany
supports them as platform features, adapted to a workspace with many people and agents.

## Rules for every primitive

- **Workspace scope.** A primitive belongs to the workspace and is granted per agent. Saving a secret does not
  give it to every agent.
- **No secrets in the model.** Secrets never enter the model context, prompts, the VFS, mruby globals, logs or the
  disk of an agent's computer. They are filled in or injected at the browser, tool or network boundary.
- **Both agent modes.** Each primitive works for agents without a computer (through connections, MCP and the
  credential broker) and for agents with one (through the browser and shell).
- **Every surface.** What a person must answer works on desktop, on the web, on a phone and in Telegram. Telegram
  uses the Mini App for anything secret, because a chat message is not a safe way to enter a secret.
- **Audit.** Every use records who, which agent, which secret or action, which run and the outcome. Values are
  never logged.

## Credentials and identity

| Primitive | What it does | Requirement |
|---|---|---|
| **Vault** | Stores logins, payment cards, contact details and API secrets. Values are write-only: an agent knows which entries exist and never sees the values. | Encrypted, per workspace, with personal and shared entries, per-agent grants, a usage audit and a rotation reminder. |
| **Secure form** | The agent asks a person for a value it must not see, such as a password, one-time code or card. The value goes straight to the page or tool. | A card in chat and in the Telegram Mini App. The value goes to the browser fill or the credential broker, and can be saved to the vault. |
| **Password manager connectors** | The agent uses logins from the company's own password manager, with a person's approval before a fill. | A `SecretSource` contract with the lookup order vault, connected password manager, secure form. 1Password first, then Bitwarden and Vaultwarden. API-secret managers and CSV import come later. |
| **Credential broker** | Injects credentials at the network or tool boundary, so the agent holds only placeholders. | One broker for connections, MCP tokens, computer egress and browser fills, with grants scoped to a run. |
| **Agent inbox** | An agent can have its own email address for sign-ups, notifications and one-time codes. | Optional per agent, readable through the VFS. Outbound mail needs approval by default. A phone number may come later. |
| **One-time codes** | Reads codes from a connected mailbox or the agent's inbox. | Used by the fill or the broker, and removed from the model context where possible. |

## Handoff and supervision

| Primitive | What it does | Requirement |
|---|---|---|
| **Takeover and hand back** | A person takes control for single sign-on, passkeys, CAPTCHAs or bank checks, presses "I'm done", and the agent continues. | A computer panel with a remote screen on web and phone. The agent asks with a card that states the reason. The signed-in session stays in the agent's browser profile. |
| **Live view and work log** | Watch what the agent does. Watching does not give control. | The live run in chat plus the computer panel, with separate permissions to view and to control. |
| **Approval cards** | Explain what, why and the source, with one-tap answers. | Scoped grants: once, this run, this task, for a time, always. Later calls must match exactly. After three approvals of the same pattern the card offers an "always allow", and admins can restrict who may accept it. Many similar actions become one card with a toggle per item. Reversibility and the workspace preset decide which actions need a card. |
| **Autonomy slider** | *Ask first · Balanced · Autopilot*, per agent. | Each position is a named bundle of grants, capped by the preset and the hard-deny floor. The slider only writes grants into the policy engine. New agents start at Balanced. |
| **Non-blocking approvals** | The agent does other work while an approval is pending. | A run parks the blocked step and continues independent steps. |
| **Mandatory handoff and hard-deny floor** | Some actions always go back to a person; some are never allowed. | A platform floor that a workspace can tighten and never loosen. |
| **Ask and notify** | A blocking question, or a progress update that needs no answer. | Two separate agent tools and two card types. |
| **File handoff** | People and agents exchange files during a task. | A file dropped into chat lands in the VFS. The agent hands files back as attachments. |

## Payments

| Primitive | What it does | Requirement |
|---|---|---|
| **Single-use virtual cards** | The agent asks for a one-time card showing merchant, items and total. A person approves, pays another way, or denies. | A card-issuer connection, later. |
| **Saved cards** | The agent pays with a card in the vault. | Never silently. Personal asks, or uses a spend cap per agent. Team uses a budget per agent. Company uses a budget, and two approvers above a threshold. |
| **Spend caps** | Limits per agent, workspace and merchant. | One budget system for tokens, compute and spend. Work pauses at the limit. |

## Control

| Primitive | What it does | Requirement |
|---|---|---|
| **Pause, stop, cancel schedule, delete** | Four different things. Stopping work does not undo what is done. | Separate controls in the UI and the API. |
| **Kill switch** | Stops one agent, or all agents in a workspace, at once. | Admins only, audited, also available in Telegram. |
| **Trash and purge** | A delete can be undone, so it needs no approval. | Delete goes to a 30-day trash; in Company it is a proposal. Purge is automatic in Personal, needs approval in Team and two approvers in Company. |
| **Budgets that pause** | Token, compute and spend limits pause the work and ask. | Part of the governance phase. |

## Work, routines and memory

| Primitive | What it does | Requirement |
|---|---|---|
| **Routines** | One named, recurring piece of work owned by an agent. | See [Connections, Events and Routines](connections-events-routines.md). |
| **Teach by demonstration** | Turn work done once into a routine or skill. | First "save this task as a routine" from the run log. Later, recording a person on the agent's computer. |
| **Action items and notes** | A structured list of open items and notes kept by one writer. | Areas in the VFS owned by the agent, with a single-writer rule. |
| **Daily brief and monitors** | A morning summary, and watchers that speak up only when something is new. | Read-only routines with "notify only if new" checkpoints. |
| **Memory controls** | View, edit and forget memories, each with its source. | Memory on the agent profile. Every forget is audited. |

## Computer

| Primitive | What it does | Requirement |
|---|---|---|
| **Persistent browser profile** | Sign-ins survive between tasks. | One profile per agent computer, not shared across agents by default. |
| **Snapshot, fork and rollback** | Save and restore the state of a computer. | Through the [`ComputerProvider` contract](computer-provider-contract.md). |
| **Ports and preview links** | Share a running app. | Always needs approval, limited in time, and requires sign-in. |
| **Connected local computer** | The agent uses a machine a person connected. | Later, as a [connected host](oc-cli-and-hosts.md). |

## Phases

- **Phase 2 (computer):** vault, secure form, credential broker, takeover, persistent browser profile, live view,
  ports with approval, the hard-deny entries for moving money and changing passwords, agent inbox and one-time
  codes.
- **Phase 3 (governance):** password manager connectors, scoped grants, the full hard-deny floor, non-blocking
  approvals, separate controls, kill switch, spend caps, daily brief and monitors, memory controls.
- **Later:** virtual cards, phone numbers, teach by demonstration, connected local computers, CSV import.

## Open questions

- Which password manager APIs for agents work from a self-hosted server, and not only from a browser extension or
  desktop app.
- Whether the vault uses the application key, or can use an external key service.
- How a takeover screen reaches phones and Telegram with acceptable delay.
