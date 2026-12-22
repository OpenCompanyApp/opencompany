# Native Clients: Rune Desktop on a Shared Rust Core

Status: **Accepted** (owner, 2026-12-22). Nothing here is implemented.
Direction: [Product Direction](../PRODUCT_DIRECTION.md) pillar 4.
Related: [API-first client split](../architecture/api-first-client-split.md),
[realtime stream](../architecture/realtime-stream-protocol.md),
[`oc` CLI and hosts](oc-cli-and-hosts.md), [Artifacts and Forms](artifacts-and-forms.md),
[UI structure and agent editing](ui-structure-and-agent-editing.md). Tracked in GIN-5639.

This document owns the native client architecture: the desktop toolkit, the shared client core, how
artifacts render outside a browser, and the order of work. It does not own the API contract, the
product UX or the artifact security model.

## Decision

1. **Desktop is a native app built with [Rune](https://github.com/anomalyco/rune)**, a Rust UI
   framework that draws with the GPU. This replaces the 2026-11-09 plan to wrap the SPA in Electron.
2. **Browsers keep the Vue SPA** in `clients/web`. It stays a complete client. Rune's web target is
   experimental and is not used.
3. **All native clients share one Rust client core** with no UI code in it.
4. **The server stays authoritative.** One Avok server holds a company's data. Clients keep a cache,
   never a second source of truth.
5. **Mobile starts as the installable PWA with Web Push**, as before. The native mobile app uses the
   same core. Rune on iOS is tested first, with SwiftUI as the fallback. Capacitor is no longer
   planned.

## Why Rune

- Avok's backend, the `oc` CLI and the client core are Rust, so the desktop app calls the core
  directly. Electron needed a Node addon or a sidecar.
- Chat, tables, approvals and live agent activity need fast lists and frequent small updates. Rune
  mounts only the visible rows and does not re-run views to animate.
- Agents can check their own UI work: a Rune app renders to PNG, prints its element tree and replays
  scripted input without a display.
- One codebase covers Linux, macOS and Windows with one design language, while input methods,
  accessibility, clipboard and tray follow the operating system.
- Rune is MIT licensed, which is compatible with the AGPL application.

The reason for choosing Electron was one tested Chromium instead of differing system web views. With
Rune the interface needs no web view at all. Only interactive HTML artifacts do.

## Architecture

```text
             One Avok server per company (self-hosted or Cloud)
      PostgreSQL · files · policy · agents · /api/v1 · realtime stream
                                  |
        +--------------+----------+-----------+----------------+
        |              |                      |                |
     Vue SPA     Rune desktop app        Mobile app        `oc` CLI
     (browser)         |                      |                |
                       +------ shared Rust client core --------+
                         sign-in · API · stream · cache · outbox
```

- **Compute can be distributed, data is not.** A user's own machine joins as a
  [connected host](oc-cli-and-hosts.md) over an outbound connection and does work for agents. CRM
  records, documents and messages stay on the server.
- **One app, several servers.** The app can hold several contexts, for example a self-hosted company
  and a Cloud workspace. Each has its own credentials, cache and stream connection. Nothing is
  synchronised between servers.
- **No private endpoints.** The desktop app uses only `/api/v1` and `opencompany.stream/v1`.

### Shared client core

The core builds on the generated `oc-api` crate, lives with it in the Apache-2.0 `opencompany-cli`
workspace, and owns:

| Area | Contract |
|---|---|
| Contexts and sign-in | Server, workspace and identity. Tokens live in the OS credential store |
| API | Typed calls, pagination, retries with idempotency keys, version negotiation |
| Stream | Subscriptions, resume from cursor, replay after a gap, full reload when the cursor is too old |
| Cache | Recently used data per context, keyed by identity. It is disposable |
| Outbox | Messages and edits that can wait. Each entry has an idempotency key and a visible state |
| Approvals | List, answer and result state |

Invariants:

- The core never depends on Rune or any other UI crate. If Rune stalls, only the interface is replaced.
- **Approvals, sends, purges, spend and exposure changes never wait in the outbox.** They need a live
  answer from the server, because policy may have changed while the client was offline.
- Losing access removes the affected cached data on the next contact with the server. Signing out
  deletes the context's cache and token.
- Edits to a record carry the version they were based on. A conflict is shown, never silently overwritten.

### Desktop app

- Lives in `clients/desktop` as its **own Cargo workspace**, so Rune's dependencies and toolchain do
  not enter the server build. It is AGPL-3.0-only like the rest of the application.
- Follows the accepted UI structure: one left rail, Home, three panes and flat Spaces. Design tokens
  come from one shared source for the SPA and the desktop app.
- **Look:** the [table mockup](../ui/mockups/avok-table-2026-12.html) is the reference, and the rules are in
  [Visual style](ui-structure-and-agent-editing.md#7-visual-style). On Omarchy the app takes its colours,
  font and corners from the desktop and follows a theme change while it is open.
- Slow work runs in the core's background tasks. Rune runs app logic, layout and painting on one thread.
- Self-hosted privacy rules apply. The app sends no telemetry, and update checks are visible and can
  be turned off. Package-managed installs leave updates to the package manager.

## Content and artifacts

| Content | Desktop rendering |
|---|---|
| Images, animated images, video, audio | Native |
| Markdown, code, Mermaid, charts, tables | Native |
| Artifact **Pages** (declarative blocks) | Native, from the same block data as the SPA |
| PDF | Native preview if it proves good enough on Linux, otherwise opened externally |
| Docs editing | Opens in the browser until Rune's rich text round-trips Avok documents without loss |
| **Interactive HTML artifacts** | Preview image and **Open** in the browser first, then an embedded web engine |

Rune ships no web view, but it lets an app host one:

- **macOS and Windows:** WKWebView and WebView2 placed in the layout through `El::native_view`.
- **Linux:** WebKitGTK cannot be embedded in a Wayland window, because GTK opens its own display
  connection. Instead, Chromium (CEF) runs as a separate process and its frames are drawn into the
  Rune window. Two MIT-licensed projects have code for this: OpenCode's
  [browser engine](https://github.com/anomalyco/opencode/tree/dev/packages/desktop/apps/browser-engine),
  written for Rune, and [Omasium](https://github.com/bowerbird-si/omasium), written for GPUI.

Rules for the embedded engine:

- It is an **artifact host, not a browser**: no address bar, tabs, extensions or saved logins. External
  links open in the user's browser. The browser an agent uses stays on the agent's computer.
- It loads artifacts only from the user-content origin, with the same default-deny CSP and MCP Apps
  bridge as the SPA. It never receives an API token. The app relays bridge calls on behalf of the viewer.
- **It must run with Chromium's process sandbox.** If the system cannot provide it, the app opens the
  artifact in the browser instead.
- On Linux it is an optional component of well over 100 MB, installed separately and only when wanted.
  Whoever ships it also ships its security updates.

## What the server still needs

Found by reading the code at `6050828a`; not exercised.

| Need | State | Issue |
|---|---|---|
| Bearer tokens on `/api/v1/workspaces/*`, personal access tokens | Present | GIN-1754 |
| Device sign-in | Logic and tests exist; no HTTP routes | GIN-1934 |
| Live updates with cursors and replay | Present | GIN-1755 |
| Filter and sort table rows on the server | Missing. Rows take only state, search and a cursor, up to 100 per page | GIN-5641 |
| Version check when editing a row | Missing | GIN-5642 |
| Push notifications and device registration | Missing | GIN-1756 |
| User-content origin for artifacts | Missing | GIN-1911, GIN-1178 |

## Risks

Verified on 2026-12-22 against Rune revision `22b484a`, by reading its source and documentation.

| Risk | Response |
|---|---|
| Rune is two months old and has no stable release | Pin an exact revision. Upgrade in dedicated pull requests on a regular rhythm |
| It changes quickly, and one contributor wrote most of the commits | Keep the core UI-free and wrap Rune components in our own, so breaking changes land in one place |
| Rich text loses some content in HTML round trips | Docs editing stays in the browser until a round-trip test passes |
| On Wayland an embedded native view disappears when partly scrolled out of view, and keyboard focus is not forwarded | Draw Chromium's frames as a surface instead of using `native_view` on Linux |
| Two interfaces to maintain | Share tokens, API types and behaviour tests. The SPA stays the complete client |

A small Rune app measured on Linux was about 60 MB stripped (18 MB compressed) and used about 94 MB of
memory. Startup time, frame rate and the cost of an upgrade have not been measured.

## Order of work

Phase 0 security work still comes first.

1. **First slice, on Linux (Omarchy)** (GIN-1758). Sign in, chat with an agent, watch it change a CRM table live,
   then approve or undo. It also shows one interactive artifact inside the window.
2. **Desktop v1.** Rail, Home, chats, approvals, run activity, notifications and tray. Tables and
   Issues follow in Phase 1b, with server-side filtering.
3. **Artifacts.** Native Pages and previews, then the embedded engine per platform.
4. **Packages.** Linux first, then signed macOS and Windows builds.
5. **Mobile.** Test Rune on an iPhone against the same slice, then choose Rune or SwiftUI.

### What the first slice must show

It confirms the approach; it does not reopen the choice of Rune without a serious failure.

- Cold start, scrolling through a long chat and a table of 10,000 rows or more, and memory after an
  hour are measured and recorded, next to the SPA on the same machine.
- Reconnecting after sleep or a network loss misses no messages and shows no duplicates.
- Text input works with an input method, and the main flow works with a screen reader.
- One Rune upgrade is done and its effort recorded.
- An interactive artifact runs with the process sandbox on and reaches the server only over the bridge.

## Open questions

- Which code the Linux artifact engine starts from: OpenCode's or Omasium's.
- Whether the desktop app can also run the connected-host daemon, or only manages an installed `oc host`.
- How much is available offline beyond reading recent data and queueing messages.
