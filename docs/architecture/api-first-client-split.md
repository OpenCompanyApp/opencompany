# One API for every client

OpenCompany has one backend and one public API. The web client, and later the desktop app, the mobile app and the
`oc` command line, use the same versioned API and the same realtime stream. No client has a private endpoint.

This document says what that requires and what is still missing. The wire rules are in
[API v1 conventions](api-v1-conventions.md) and the [realtime stream protocol](realtime-stream-protocol.md).
[Product Direction](../PRODUCT_DIRECTION.md) pillar 4 is the decision behind it.

## Clients

| Client | State | Design |
|---|---|---|
| Web, a Vue single-page app in `clients/web` | Built. Stays the complete client | [UI structure](../planning/ui-structure-and-agent-editing.md) |
| Telegram bot and Mini App | Built. The bot runs on the server and calls the same application services | |
| Desktop, a native Rune app | Planned | [Native clients](../planning/native-client.md) |
| Mobile: an installable web app with push first, native later | Planned | [Native clients](../planning/native-client.md) |
| `oc`, the command line and connected-host daemon | Planned, in its own Apache-2.0 repository | [`oc` CLI and hosts](../planning/oc-cli-and-hosts.md) |

Self-hosters use every client against their own server.

## Rules for every endpoint and event

1. **Public from the start.** The operation is in the OpenAPI document before a client uses it. CI fails when
   the document and the routes differ.
2. **Explicit workspace.** The workspace ID is in the path. Membership is checked before any lookup, queries
   run through a `WorkspaceScope`, and an object from another workspace looks the same as a missing one.
3. **Decisions happen on the server.** Every client goes through the same policy engine. A check that exists
   only in a client does not count.
4. **A token narrows, never widens.** Effective permission is the person's permission intersected with the
   token's scopes.
5. **Agents act for someone.** Every agent call carries the person it acts for. Effective access is the
   agent's grants intersected with that person's access.
6. **An agent never approves anything.** Eligibility is checked at the approval endpoint, whichever client asks.
7. **Events come from the workspace event log.** Each subscriber gets only what they may read now. Payloads are
   untrusted data. Large payloads are fetched through the API.
8. **Mutations can be retried.** Where a retry could repeat an effect, the operation takes an idempotency key.
9. **Provider and model lists come from the server.** Clients hardcode none.

## Sign-in for native clients

Browsers use a first-party session cookie with CSRF protection.

Personal access tokens (`oc_pat_…`) already work as bearer credentials on the API and the stream. A token acts as
its owner in one workspace, has scopes and an expiry of at most a year, and can be listed and revoked. It is
issued through the API; the web client has no screen for it yet.

**Device sign-in** gives `oc` and native apps such a token without a password. The person approves the device in
their browser, for one workspace ([how it works](api-v1-conventions.md#sessions-and-email-links)). Apps keep the
token in the operating system's credential store.

Still to build:

- **Authorization code with PKCE** where a browser redirect works.
- **Device sessions** that the user and admins can list and revoke.
- **Host tokens** for connected hosts. They are limited to the host's approved capabilities, are rotated, and
  can never act as a person or approve anything.

No client ever receives an agent's identity; agent calls are made by the server. The sign-in OpenCompany offers
to its own clients is separate from the connections it makes to external services. SSO is not claimed.

## Contracts that agents and command-line tools need

These help every client, and `oc` depends on them:

- **Dry run.** A mutation that produces a change set can return it, with the policy decision per item, without
  applying it.
- **Pending approval is a typed result.** It names the approval, what will happen and why, who can decide, and
  how to wait for the decision.
- **Waitable operations.** Runs, change sets and approvals can be followed on the stream by ID, so `--wait` needs
  no polling.
- **Actionable errors.** A stable code, a message, and the next step when there is one.

Today the API returns `202` with the approval for operations that need one, and the stream has topics for runs,
approvals and change sets. Dry run and next steps are not general yet.

## Push notifications (planned)

Push is for approvals addressed to you, mentions, takeover requests and chosen routine results. The backend sends
it from event-log entries. The payload holds no secrets and as little content as possible, and opens the right
place in the client. Approving from a notification uses the normal approval endpoint and checks. Self-hosters
bring their own push credentials or leave push off. Mobile web gets push first.

## Separate origins (planned)

Artifacts and public forms never run on the application's origin. The design is in
[Artifacts and Forms](../planning/artifacts-and-forms.md).

- **User content.** Interactive artifacts load in a sandboxed frame from their own origin, set with
  `ARTIFACT_ORIGIN`. That origin has no session cookies and no tokens, and a default-deny content policy.
- **Bridge.** An artifact talks only to the client that shows it, over the MCP Apps bridge. The client relays
  calls for the viewer, limited to the artifact's own bindings and endpoints.
- **Public forms and shared links** use an origin without sign-in cookies, with only the endpoints they need.

Without a separate origin, a self-hosted installation falls back to an opaque-origin sandbox, and Admin shows that
isolation is reduced.

## Open questions

- Whether native apps also need authorization code with PKCE, next to device sign-in.
- Whether the AI Gateway and the API share a version scheme.
- How `oc` finds the right server for a workspace once both Cloud and self-hosted servers exist.
