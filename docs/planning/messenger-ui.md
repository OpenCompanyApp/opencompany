# Messenger

Status: accepted design for Phase 1, partly built. The web client has direct messages, public and private channels,
attachments, live updates and approval cards. It has no Home, no reply threads, no context pane and no routines
written from chat.

This page says what the messenger must do. The [UI structure](ui-structure-and-agent-editing.md) owns the layout, the
rail and change-set review. The [governance model](../architecture/governance-model.md) decides who approves what.
The [catalog](agent-primitives-catalog.md) owns the agent features that appear here.

## Rules

1. Every client uses only the [public API and the realtime stream](../architecture/api-first-client-split.md). The
   same card and event contracts serve the web app, the desktop app, Telegram and the [`oc` CLI](oc-cli-and-hosts.md).
2. Live updates come from the workspace event log. Polling is not a primary path.
3. The server decides access. Hiding a control is never the protection.
4. Secrets are never typed into chat. The composer warns and offers a secure form.

## Scope

| Area | Phase 1 | Later |
|---|---|---|
| Shell | One rail, three panes, search and commands, bottom bar on phones | Spaces (4) |
| Home | Needs you, results, FYI | Daily brief (3) |
| Chats | Direct messages, groups, channels, sections, unread counts, mentions, reply threads | |
| Run activity | Typed steps, plan checklist, stop and redirect | |
| Approvals | Cards at the point in the run, one tap, first time per target | Batches, learned exceptions, autonomy slider (3) |
| Context pane | Issue, table, document, file, artifact preview, run, thread details | Computer (2) |
| Artifacts | Cards, live preview, versions | Endpoints and forms (2), public publishing (3) |
| Routines | Written in chat | Save a task as a routine, monitors (3) |
| Files | Google Drive in Files | Other storage (3) |

## Home

Home is the first screen. It is not called Inbox, because the Mail app and agents have inboxes.

- **Needs you:** approvals, questions, takeover and sign-in requests for this person, each answerable in place.
- **Results:** finished runs, routine output, work handed back.
- **FYI:** workspace activity from the event log, with its cause ("started by routine X after a change on Drive").

Home shows only events about things the viewer may read. Payloads are untrusted and shown as text.

## Chats

- Agents carry an "Agent" label and their own avatar. The word "Assistant" is not used.
- In a group, an agent answers when it is mentioned, assigned something, or when the group's policy says so.
- A handoff between agents is a card that shows the chain.
- Private context, such as direct messages and private memory, stays out of group chats unless someone chose to
  summarise it there.
- A completed run is not called "achieved" unless the result was checked.

## Cards

Cards are typed data from the API. Every client draws them the same way and updates them in place.

| Card | Phase |
|---|---|
| Record, document or file: open, assign, mention | 1 |
| Run summary: outcome, changes, cost, revert | 1 |
| Question, and progress update | 1 |
| Handoff, routine, approval, artifact | 1 |
| Plan with a sample of the changes, and change-set review | 1 for tables, 4 for everything |
| Secure form, takeover, sign-in request | 2 |
| Outside agent at work | 2 |
| Form with its number of submissions | 2 |
| MCP App from an outside server | 5 |

## Approvals

Most work needs no approval. Reads, drafts and reversible edits just happen, and show in the run and on Home with a
revert link. An outside send, spending, wider exposure and proposals ask a person.

- **Who answers** depends on the preset: the owner in Personal, the agent's manager or an admin in Team, and the
  approver policy in Company. The server decides who may answer.
- **Where.** The card appears in the approver's direct message with the agent, on Home and in Telegram. In a group
  chat the run only shows "waiting for" and the name.
- **The card** says what will happen, why, where the request came from, for whom the agent acts, and whether
  untrusted content was involved. Secrets are removed.
- **One tap.** The answer goes to the policy engine through the API. It is never read from chat text. An answer on
  one device updates the others.
- **Always for this recipient.** The first send to a new recipient or domain asks. The card offers "always for this
  recipient" or "always for this domain".
- **Batches.** "Send 12 follow-ups" is one card with a switch per item.
- **Not blocking.** Only the step waits. The run continues with other steps.
- **A changed MCP tool** shows the difference and needs approval again.
- **"Why can't Ada see this?"** opens the reason: Space membership, a grant, the person she acts for, or a rule.

A Personal workspace has no Governance area or role screens. Team and Company have one, for policies, exceptions,
approvers, budgets and audit.

## Outside agents

A person or an agent can hand a task to an outside coding agent. It is visually different from a teammate.

- The card shows the provider, repository, state, latest events, cost, **Follow up** and **Stop**.
- Results come back as a pull request, a change set or an artifact. The card says so when something cannot be
  reverted.
- Starting one sends company context outside, so the first time per provider and repository asks. A routine never
  does this silently.
- A provider or repository that an admin has not allowed is shown greyed out, with the reason.
- Keys stay in the vault, and reported use counts against the agent's budget.

## Artifacts, routines and files

- An [artifact](artifacts-and-forms.md) card opens a live preview in the context pane that refreshes as the agent
  edits. Publishing is a governed action on the card. Admin lists every published surface.
- Each person has a list of finished output from their agents, apart from chat history.
- A [routine](connections-events-routines.md) is written in chat: the agent drafts a card with triggers, mode, output
  and limits, and a person confirms. Output names the routine and its trigger.
- Drive files appear in Files and in the VFS. Access is what both Drive and OpenCompany allow.

## Agents without a computer

The computer pane is shown only for agents that have one. Other agents have no empty pane, no disabled tab and no
warning. Their profile can suggest a computer, and says so plainly when an admin chose to leave it out.

## Done when

- A team does a full day's work with agents from chat, including Drive files: start on Home, message an agent, form a
  group with a colleague and a second agent, answer an approval, open a file next to the chat, let an agent edit a
  document and revert it, and create a routine.
- An approval is never actionable in a group chat, and the agent that asked can never answer it.
- An answer in Telegram updates the card on the web, and the other way round.
- An event that a viewer may not read never reaches Home, also across workspaces.
- An artifact preview cannot read the app's cookies or call tools outside its own set.

## Open questions

- Which "always" options ship in Phase 1. Proposed: "once" and "always for this recipient".
- The default for which agent answers in a group.
- How much run activity others in a channel can see.
- Where the list of finished output goes in the rail.
- Who may ask for a computer for an agent, and where that request lands.
