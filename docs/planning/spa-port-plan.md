# Port the Current UI to a Decoupled SPA

Status: **Complete** (GIN-2774). Avok serves the root-mounted SPA following GIN-2889. The baseline and migration sections below are historical.
Verified: against `main` at `c3f99e8` (2026-12-02), by reading `routes/`, `app/Http`, `bootstrap/app.php`,
`config/`, `resources/js`, `resources/views`, the `Dockerfile`, `docker/Caddyfile`, and the
`laravel-rust` 0.1.4 docs (auth, CSRF, routing, broadcasting, validation, pagination).
Related: [API-first client split](../architecture/api-first-client-split.md) (owns the API, auth and
stream requirements) · [UI structure and agent editing](ui-structure-and-agent-editing.md) (owns the
later redesign) · [Wayfinder routing](../architecture/wayfinder-routing.md) · the [backend rewrite plan](laravel-rust-rewrite.md) (GIN-2747).

This document owns **how today's Inertia UI moves, unchanged in look and behaviour, onto a standalone
Vue SPA** that talks only to `/api/v1` and the realtime stream. It does not own the redesign (Home, the
rail, three panes, Spaces), the backend rewrite, or the content of the API beyond what the port needs.

---

## Cutover notes

- Avok implements the HTTP v1 contract and serves the OpenCompany workspace
  stream. The SPA selects the stream from `ClientConfig.realtime`. The Avok
  Playwright smoke covers light and dark and seeds through `avok e2e:seed`.
  See the [web README](../../clients/web/README.md) for local setup.
- The unversioned app API is retired. The AI Gateway, webhook receivers, and
  Telegram file download URL still have callers. The Telegram bot stores that
  URL in messages, and the Mini App file pane emits it. Its handler resolves
  the file's workspace through the caller's current memberships.
- The legacy Chat context-budget view used a status projection that v1 does not
  expose. The domain status calculation remains covered for Telegram. Restoring
  the browser view needs a coordinated v1 projection.
- Live Telegram WebView launch remains separate from the signed fixture used
  in Playwright. Native bearer stream authentication is tracked in GIN-1754.

## Baseline and migration plan

## Summary

- **The frontend is already mostly decoupled.** 25 of the 34 rendered pages get nothing from Inertia
  but an ID (or nothing at all) and load everything from `/api/*` through `useApi()`; the other 9 are
  the auth, setup, invite, profile-edit and Telegram pages. Inertia is used
  for routing, links, four shared props (user, workspace, role, workspace list), the auth forms and
  ten `useForm` calls. That is a thin layer to replace.
- **The backend half is the bigger job.** `/api` has no version, no OpenAPI, no tokens, five pagination
  styles, mostly raw-model responses, and it finds the workspace from the **session**. The SPA can only
  be backend-neutral (PHP now, Rust later) once those are fixed, so the plan front-loads a contract
  milestone.
- **Recommended shape:** a Vue 3 + Vite + Vue Router + Reka UI + Tailwind v4 SPA in `clients/web` in
  this repository; **TanStack Query** for server state; a TypeScript client generated with
  **openapi-typescript + openapi-fetch** from a **hand-curated OpenAPI 3.1 spec** (bootstrapped once
  from the PHP code with Scramble, then edited by hand: spec-first); served as **static files from the
  same origin** as the API.
- **Auth:** the SPA starts on the existing same-origin cookie session (Sanctum already allows it), but
  only through new JSON endpoints under `/api/v1/auth/*`. The long-term model is one **opaque device
  session token**, sent as an httpOnly cookie (web) or a bearer header (Electron, Capacitor, `oc`). Both
  PHP and Rust can implement that without Sanctum and without sharing framework session tables.
- **Migration:** the SPA runs at `/next/w/{workspace}/…` next to the Inertia pages. Each page is ported
  1:1; when its SPA version reaches parity, the Inertia route redirects to it and the Inertia page is
  deleted. At cutover the SPA moves to `/`, keeping today's URLs, and Inertia, Wayfinder and the Blade
  view are removed.
- **Effort:** about **27–34 agent sessions** (roughly 9–12 working days with three sessions in parallel
  after the shell lands), in six milestones. The contract milestone (M1) is also the first thing the
  Rust rewrite needs, so it is not wasted whichever way that decision goes.
- **This changes one earlier rule.** The direction said old pages are "deleted at parity, not ported".
  Rutger asked on 2026-12-02 to port today's UI as it is first, and redesign later. The plan does that,
  with no polish on the ported pages, so Inertia and Wayfinder can be deleted completely; if accepted,
  [API-first client split](../architecture/api-first-client-split.md) and GIN-1873 should be updated to match.
- **Redesign-ready:** the shell gets named regions (rail, main, context) and a data-driven nav registry
  now, so Home, the new rail, the context pane and Spaces are added later without another rewrite.

---

## Decisions (2026-12-02)

Rutger answered the open questions (§5) on 2026-12-02:

| # | Decision |
|---|---|
| Q1 | Port every page; **Inertia is removed completely**. |
| Q2 | The SPA lives in `clients/web` in this repository. |
| Q3 | **As much cleanup as possible: "pristine quality".** `/api/v1` is a clean contract, not a version prefix on today's shapes (rules below). |
| Q4 | Workspace in the path: `/api/v1/workspaces/{workspace}/…`. |
| Q5 | Cookie session through `/api/v1/auth/*` now; device session tokens (cookie or bearer) with GIN-1754. |
| Q8 | Start now; the contract comes first. |
| Q6, Q7, Q9 | Taken as recommended (Rutger asked for an autonomous implementation): TanStack Query without Pinia, openapi-typescript + openapi-fetch, `/next/` during migration. |

What Q3 means for `/api/v1` (the full rules live in
[API v1 conventions](../architecture/api-v1-conventions.md), written in M1):

- **New, thin controllers** under `App\Http\Controllers\Api\V1`, calling the existing application
  services in `app/Domain`. No v1 route reuses an old controller. The old `/api/*` routes stay only until
  the last Inertia page that uses them is gone, then they are deleted with it.
- **Every response object is a JsonResource**, and its schema is in the spec. No raw models, no
  hand-built arrays, no `response()->json([...])` with ad-hoc keys.
- **One casing:** `snake_case` for every JSON field, query parameter and enum value, in requests and
  responses. IDs are strings. Timestamps are ISO 8601 in UTC. Booleans are booleans.
- **Every request is a FormRequest** with explicit rules; no `$request->input()` without validation.
- **One error envelope**, **cursor pagination** on every list (`{data, meta}`), single resources
  returned unwrapped, `201` with the resource on create, `204` on delete, and stable error codes.
- **Spec-first:** OpenAPI in `api/openapi/`, hand-written per area. Scramble is not needed, because v1
  is new code. CI fails on drift.
- **The SPA is rewritten against the generated types**, not adapted field by field, so the ported
  pages carry no old naming.

---

## 1. Inventory of today's frontend

### 1.1 Size

| Area | Files | Lines |
|---|---:|---:|
| Pages (`resources/js/Pages`) | 37 `.vue` | 15,460 |
| Components (all) | 147 `.vue` + 5 `.ts` | 43,192 + 883 |
| ↳ `chat` | 20 | 8,401 |
| ↳ `shared` (wrapper components) | 28 + 1 `.ts` | 7,949 + 354 |
| ↳ `docs` | 13 + 1 | 5,500 + 196 |
| ↳ `lists` | 10 | 4,216 |
| ↳ `layout` | 8 | 3,098 |
| ↳ `settings`, `integrations`, `agents` | 13 + 6 + 5 | 2,545 + 2,514 + 2,351 |
| ↳ `tables`, `calendar`, `routines`, `files`, `tasks`, `org`, `developer`, root leftovers | 44 | 6,618 |
| Layouts | 3 | 514 |
| Composables | 18 `.ts` | 4,235 |
| Types, utils, `app.ts`, `bootstrap.ts` | 9 `.ts` | 892 |
| **Hand-written total** | **187 `.vue` + 32 `.ts`** | **≈ 65,200** |
| Generated Wayfinder (`actions`, `routes`, `wayfinder`) | 133 `.ts` | 19,397 (106 tracked in git) |

### 1.2 Inertia pages and what they get

Inertia renders 34 components from 35 render calls. **27 of those calls are closures in
`routes/web.php`**; the other 8 are in `ProfileController` and six Breeze auth controllers. (The "7
Inertia controllers" count is right for controller classes, but most rendering happens in closures.)

| Page(s) | Route | Props | Data source |
|---|---|---|---|
| Chat, Tasks, Tasks/Analytics, Lists, Docs, Files, Activity, Approvals, Routines, Routines/Create, Org, Settings, Integrations, Developer/Tools, Developer/CodeConsole, Calendar, Tables | `w/{slug}/…` | none | `/api/*` |
| Tasks/Show, Approvals/Show, Routines/Edit, Tables/Show, Agent/Show, Profile/Show | `w/{slug}/…/{id}` | one ID | `/api/*` |
| Profile/Edit | `w/{slug}/profile` | `mustVerifyEmail`, `status` | web forms (PATCH/DELETE profile, PUT password) |
| Workspace/Setup | `/setup` | none | **`POST /setup` web form** |
| Workspace/Create | `/create-workspace` | none | `POST /api/workspaces` |
| Workspace/Invite | `/invite/{token}` | **full invitation model**, `token` | `POST /api/invitations/{token}/accept` |
| Auth/Login, Register, ForgotPassword, ResetPassword, VerifyEmail, ConfirmPassword | `/login` … | scalar flags, `status`, `email`, `token` | **Breeze web forms** |
| Telegram/MiniApp | `/telegram/mini-app` (public) | query-string scalars | `/api/telegram/mini-app/*` with signed `init_data`, stateless |

Dead or orphaned: `Messages/Index.vue` and `Messages/Show.vue` (no route renders them; `/messages*`
redirects to chat), `Layouts/AuthenticatedLayout.vue` and its root Breeze components (no importer), and
the legacy chat stack listed in GIN-1873.

### 1.3 Inertia-specific dependencies to replace

| Dependency | Where | Replacement in the SPA |
|---|---|---|
| Shared props `auth.user`, `workspace`, `workspaceRole`, `workspaces` (`HandleInertiaRequests::share`) | ~15 files; `useWorkspace.ts` | `GET /api/v1/me` (user, memberships with role) through a `useSession()` query |
| `<Link>` (36 files), `router.visit` (~18), `<Head>` (9), `page.url` active checks (3) | pages, sidebar, command palette, shortcuts | `RouterLink`, `router.push`, `useHead`-style title helper, `route.path` |
| `useForm` (10 files: auth, setup, profile) | auth and profile pages | a small `useApiForm()` that maps the 422 envelope to field errors |
| Wayfinder: 110 imports in 43 files; 221 `wayfinderRequest/Fetch/Url` call sites in 22 files; `useApi.ts` (747 lines) | data layer | generated client + per-resource query composables; `useApi.ts` is rewritten, not ported |
| `useWorkspace.ts` URL helpers (~25) | navigation | named Vue Router routes (`{ name: 'chat', params: { ws } }`) |
| `window.__reverb` and `csrf-token` meta, injected by Blade | `bootstrap.ts`, `apiFetch.ts` | `GET /api/v1/client-config`; XSRF cookie |
| Dark-mode boot script in `app.blade.php` | `<head>` | the same inline script in the SPA's static `index.html` |
| Three CSRF styles (axios cookie, meta tag, manual cookie read) | `bootstrap.ts`, `apiFetch.ts`, MiniApp | one client middleware |

Composables that touch Inertia: only `useWorkspace`, `useCodeCompletions` (`usePage`) and
`useKeyboardShortcuts` (`router`). The other 15 (realtime, presence, typing, Monaco, TipTap, markdown,
file manager, memory settings, color mode, toasts…) move as they are. There is **no store library**
today: state lives in module-level composables.

### 1.4 Other areas

| Area | Today | Port impact |
|---|---|---|
| Realtime | Echo + pusher-js on Reverb. Private `chat.{id}` (MessageSent, typing, token-stream `text_*`), `workspace.{id}.agents/.tasks/.approvals/.vfs`, presence `workspace.{id}.online`, `notifications.{userId}`. Auth via `/broadcasting/auth` with the session cookie | Works unchanged from the same origin. Wrapped behind a realtime adapter (§3.6). Gaps to fix on the way: `task.{id}` has no channel authorization; `App.Models.User.{id}` uses an int cast on string IDs |
| Forms and validation | Default Laravel 422 `{message, errors}`; inline `validate()` almost everywhere; ad-hoc `{error}` shapes too | Error envelope (§2.4) |
| Uploads | Multipart `FormData`, one request per file, 100 MB cap; message and document attachments land on the **public** disk as `/storage/…` | Same endpoints under `/api/v1`. Downloads via `<a href>` work with the cookie; bearer clients need a signed download URL (§2.7) |
| Monaco | npm `monaco-editor`, module worker, Ruby only, `manualChunks` | Moves as is; Vite config carries over |
| TipTap, Pixi/d3 org graph, Vega charts, highlight.js | npm | Move as is |
| Auth pages | Breeze session controllers rendering Inertia; no 2FA, no OAuth, no passkeys; registration only before the first workspace exists | New JSON endpoints `/api/v1/auth/*`; SPA pages reuse today's templates |
| Telegram Mini App | Public Inertia shell; every call sends signed `init_data`; no session | A second Vite entry (no app shell); the easiest page to port |
| Dark mode | `localStorage['color-mode']` + `.dark` on `<html>`; Tailwind v4 `@custom-variant dark` | Unchanged; the boot script moves to `index.html` |
| Tests | 14 Dusk browser tests (PHP); no Vitest; Playwright installed but unused by tests | Dusk is PHP-bound; replace with TypeScript tests (§4.4) |
| Build | Docker stage runs `php artisan wayfinder:generate`, then Vite with `WAYFINDER_SKIP_GENERATE=true` | The SPA build needs no PHP |

---

## 2. API gap analysis

### 2.1 Today's `/api`

- 257 routes under `/api` (89 GET, 104 POST, 25 PATCH, 29 DELETE, 10 PUT), from 49 controllers. 192 are
  in the main workspace group (`throttle:api`, `resolve.workspace`, `workspace.writer`) and 54 in its
  admin subgroup.
- **Auth:** Sanctum `statefulApi()`; the session cookie only. There is **no `auth` middleware** on the
  main group: `ResolveWorkspace` returns 401 when there is no user. No personal access tokens. AI Gateway
  keys (bearer) and Telegram `init_data` are separate machine paths.
- **Workspace:** the route slug, then `X-Workspace-Id` (only tests send it), then
  `session('current_workspace_id')`, then the user's first workspace. **API calls from the UI rely on the
  session fallback**, which no stateless client and no second backend can share.
- **Shapes:** 3 API Resources; the rest return raw models, hand-built arrays, or ~273 `response()->json`
  calls. Keys mix camelCase and snake_case.
- **Pagination:** five styles (length-aware `paginate`, paginator plus extra fields, `limit` only,
  `limit/offset` with `hasMore`, unpaginated `{data}`). No cursor pagination.

### 2.2 What the UI gets outside the JSON API, and the endpoint it needs

| Today (Inertia prop or web route) | `/api/v1` endpoint needed | Exists today? |
|---|---|---|
| `auth.user`, `workspace`, `workspaceRole`, `workspaces` shared props | `GET /api/v1/me` → user + memberships (`workspace`, `role`) | No (`GET /api/workspace` returns only the current workspace) |
| `window.__reverb` (Blade) | `GET /api/v1/client-config` (public): instance name, realtime endpoint and key, enabled auth methods, upload limits, feature flags that are config not remote | No |
| `csrf-token` meta | `GET /api/v1/auth/csrf` → sets `XSRF-TOKEN` (backend-neutral alias of `/sanctum/csrf-cookie`) | Sanctum route only |
| `POST /login`, `POST /logout` | `POST /api/v1/auth/login`, `POST /api/v1/auth/logout` | No |
| `POST /register` (+ `_setup`), `GET/POST /setup` | `GET /api/v1/setup/status`, `POST /api/v1/setup` (first user + workspace), `POST /api/v1/auth/register` | No (`POST /api/workspaces` covers only the logged-in case) |
| Forgot, reset, verify-email resend, confirm password | `POST /api/v1/auth/password/forgot`, `…/password/reset`, `…/email/verification-notification`, `…/password/confirm`; `GET /api/v1/auth/email/verify/{id}/{hash}` stays a signed link that redirects into the SPA | No |
| `PATCH/DELETE w/{slug}/profile`, `PUT /password` | `PATCH /api/v1/me` (resets `email_verified_at` on email change, unlike today's `PATCH /api/users/{id}`), `PUT /api/v1/me/password`, `DELETE /api/v1/me` | Partly |
| `invitation` model as a page prop | `GET /api/v1/invitations/{token}` (public, minimal fields) | No |
| `canResetPassword`, `mustVerifyEmail`, `status` flash props | fields on `client-config` and `me`; flash becomes client-side toasts | No |
| Workspace switch by URL (session write) | none: the workspace is in every `/api/v1` path | n/a |
| `GET /telegram/link/{token}` (signed, redirects with flash nobody shows) | stays a server redirect; target becomes the SPA URL with `?linked=1` | Keep |
| `/broadcasting/auth` (session) | `POST /api/v1/realtime/auth` (alias that accepts cookie or bearer) | Session only |
| `GET /api/files/{id}/download` via `<a href>` | keep for cookie mode; add `POST …/files/{id}/download-url` (short-lived signed URL) for bearer clients | Cookie only |

Every other page already calls `/api/*`; for those the gap is only the version prefix, the explicit
workspace and the conventions below.

### 2.3 Versioning `/api/*` into `/api/v1`

- **Path-scoped workspace:** `/api/v1/workspaces/{workspace}/…` (workspace ID, not slug, because slugs
  change). Self-describing, cacheable, the natural TanStack Query key, easy to route in Rust.
  `ResolveWorkspace` already reads a route parameter first; it gains an ID parameter and **never falls
  back to the session for `/api/v1`**. Non-workspace routes (`/me`, `/auth/*`, `/setup`, `/invitations`,
  `/client-config`, workspace list and create) live at the top of `/api/v1`.
- **Mechanics:** a new route file `routes/api_v1.php` that maps to the **same controllers** at first.
  Each area is then brought up to the conventions while its pages are ported (wave by wave, §4.2):
  a JsonResource per type (this becomes the response schema), cursor pagination, the error envelope.
  The unversioned `/api/*` stays for the Inertia pages and is deleted at cutover.
- **Status:** `/api/v1` carries an `x-stability: beta` marker in the spec until the first native client
  ships (as [API-first client split](../architecture/api-first-client-split.md) already recommends), so
  field renames stay allowed until then.
- **Field names:** keep today's names where the Vue code depends on them, and fix the casing of a
  resource when it is touched anyway. A full rename is not part of the port (open question Q3).

### 2.4 Errors

One envelope, a strict superset of Laravel's default 422, so both backends produce it cheaply:

```json
{ "message": "The name field is required.",
  "code": "validation_failed",
  "errors": { "name": ["The name field is required."] },
  "next": null,
  "trace_ref": null }
```

- `code` is stable and machine-readable (`validation_failed`, `unauthenticated`, `forbidden`,
  `not_found`, `conflict`, `rate_limited`, `approval_required`, plus the authorization engine's reason
  codes). `next` and `trace_ref` serve `oc` and the decision trace later.
- `AuthorizationDenied` already renders `{message, error}`; `error` becomes `code`. The `{error: '…'}`
  shapes in controllers go through one exception handler in `bootstrap/app.php`.
- laravel-rust's validation already returns `{message, errors}` with 422 for JSON requests, so the Rust
  side only adds `code`.

### 2.5 Pagination

- **Cursor by default:** `?cursor=…&limit=…` → `{ "data": [...], "meta": { "next_cursor", "prev_cursor", "has_more" } }`.
  Both Laravel PHP (`cursorPaginate`) and laravel-rust (`cursor_paginate`) build this natively, and it
  matches VFS keyset paging.
- `meta.total` is optional, only where a page shows counts (Tasks shows `counts`, which becomes a
  separate `…/tasks/counts` endpoint rather than paginator extras).
- Chat history: `before`/`after` message cursors (today it is `limit` only).

### 2.6 Auth for the SPA (and later Electron, mobile, `oc`, Rust)

**Recommendation: one auth model with two transports.**

| | Now (M1–M4, PHP) | Target (GIN-1754, before Electron or the Rust auth cut-over) |
|---|---|---|
| Web SPA | Laravel session cookie via Sanctum `statefulApi()`, same origin, through `/api/v1/auth/*` JSON endpoints | **Device session token** in an httpOnly, `Secure`, `SameSite=Lax` cookie, plus CSRF |
| Electron, Capacitor | — | Same token as `Authorization: Bearer`, obtained by OAuth 2.1 code + PKCE; stored in the OS keychain |
| `oc` | — | Same, by device flow |
| Server table | Laravel `sessions` | One `api_sessions` table: hashed token, user, device name, client type, scopes, last seen, revoked; listable and revocable by the user and admins |

Why not stay on framework sessions: PHP and laravel-rust session tables are not compatible (the coloring
port hit this: different column types), and laravel-rust's `api` group is stateless by design. A plain
hashed-token table is trivial in both (in Rust it is one `RequestGuard`), lets both backends run side by
side during a strangler cut-over without logging anyone out, and gives GIN-1754's per-device revocation
for free. Why not bearer tokens in the browser: a token in `localStorage` is readable by any XSS, and the
product renders user and agent content (HTML docs, markdown); an httpOnly cookie is not.

Because the SPA only ever calls `/api/v1/auth/login|logout|me`, swapping the server internals from
Laravel sessions to device session tokens **changes no SPA code**. The generated client has a
`credentials` strategy (`cookie` or `bearer`) chosen at boot, so Electron and Capacitor builds of the same
SPA switch to bearer by configuration.

### 2.7 CSRF and CORS

- **Cookie mode (web):** the server sets `XSRF-TOKEN`; the client middleware sends `X-XSRF-TOKEN` on every
  unsafe request. Laravel PHP and laravel-rust (`PreventRequestForgery`) both accept that header. Login
  first calls `GET /api/v1/auth/csrf`. This replaces today's three CSRF styles.
- **Bearer mode:** no cookies are sent, so no CSRF. The server ignores cookies when an `Authorization`
  header is present.
- **CORS:** none needed for the web SPA (same origin). For Capacitor (`capacitor://localhost`,
  `https://localhost`) and an Electron renderer served from `app://`, the server allows exactly those
  origins on `/api/v1/*` with `credentials: false` (bearer only). Self-hosters can add origins in config.
  `config/cors.php` does not exist today; it gets added with `/api/v1`.
- **Downloads in bearer mode:** `<a href>` cannot carry a header, so files get a short-lived signed URL
  (`…/download-url`). Public-disk attachments (`/storage/…`, reachable by anyone with the URL) are a known
  security gap (CURRENT_STATE "Still open"); the port keeps today's behaviour and does not fix it.

### 2.8 Realtime contract

| Stage | Transport | Contract | Works on |
|---|---|---|---|
| Now (port) | Echo + pusher-js on Reverb (Pusher protocol) | Today's channels and event names, documented in the spec as an `x-realtime` appendix; auth through `POST /api/v1/realtime/auth` | PHP + Reverb; laravel-rust also speaks the Pusher protocol and `/broadcasting/auth` |
| Later (GIN-1755) | OpenCompany stream (WebSocket, SSE fallback) fed from the event log | Typed events with `type`, `subject`, cursor; resume after reconnect | Any gateway, including the planned Rust one |

The SPA never touches Echo directly. A `realtime` module exposes **typed topics**
(`subscribe('chat.message.created', { channelId }, handler)`), and a transport adapter maps them to Echo
channels now and to stream subscriptions later. Handlers either patch the TanStack Query cache or
invalidate a key, so switching transports changes one adapter file. Fixes to make while porting: add
authorization for `task.{id}`, fix the int cast on `App.Models.User.{id}`, and route the agent
token-stream broadcasts (`text_delta` and friends, sent with `Broadcast::on()` from
`RespondToChatMessage`) through documented event types.

### 2.9 The spec and its CI

- **Spec-first, bootstrapped once.** Hand-writing 257 routes from nothing is slow, so: run
  `dedoc/scramble` (a dev dependency, used once) to produce a draft from the PHP code, commit it as
  `api/openapi/` (OpenAPI 3.1 YAML, one file per tag so parallel sessions don't conflict), then remove
  Scramble. From then on the YAML is the source of truth and code follows it. Redocly CLI lints and
  bundles it.
- **CI checks:**
  1. lint and bundle;
  2. route drift: every `/api/v1` route in `route:list` is in the spec and vice versa;
  3. PHP feature tests validate real responses against the spec (`osteel/openapi-httpfoundation-testing`
     or equivalent);
  4. the generated TS client is regenerated and must have no diff.
- **Backend-neutral conformance:** Schemathesis (or a TS contract suite) runs against a seeded backend
  from the spec. The same job later runs against the Rust backend, like the governance conformance
  vectors in `tests/conformance/authorization`.

---

## 3. Target architecture

### 3.1 Stack

| Concern | Choice | Why |
|---|---|---|
| Framework | Vue 3.5 + Vite + TypeScript | Already in use; components move over with little change |
| Routing | Vue Router 4 (already installed; no router instance today) | Standard; history mode; nested and named views for the later three-pane layout |
| Components | Reka UI + today's `Components/shared` wrappers | Already the base of the shared components |
| Styles | Tailwind v4, today's `resources/css/app.css`, `.dark` class variant | No restyle in the port; tokens come with the redesign (GIN-1872) |
| Server state | **TanStack Query for Vue** | Caching, dedupe, retries, optimistic updates and cache patching from realtime events. It replaces the hand-rolled `useFetch` in `useApi.ts`. Pinia adds nothing for server state, and client state (color mode, toasts, tree expansion) already lives in small composables, so no Pinia |
| API client | **openapi-typescript + openapi-fetch** | Types only plus a ~6 kB fetch wrapper; middleware hooks for credentials, CSRF and errors; runs unchanged in Electron and Capacitor. Orval and hey-api generate more code than the port needs |
| Realtime | `laravel-echo` + `pusher-js` behind an adapter | §2.8 |
| Unit and component tests | Vitest + Vue Test Utils | Vite-native |
| End-to-end | `@playwright/test` (TypeScript) + `playwright-cli` for agent smoke checks | Backend-neutral, replaces Dusk |

### 3.2 Layout in the repository

```
clients/web/                  # the SPA (own package.json; no PHP needed to build)
  index.html                  # dark-mode boot script, no server templating
  telegram.html               # second entry: Telegram Mini App
  src/
    api/                      # generated schema types + client factory + query composables per resource
    realtime/                 # topic registry + Echo adapter (stream adapter later)
    session/                  # useSession (me, memberships, current workspace), auth guard
    shell/                    # AppShell with rail | main | context regions, nav registry, command palette
    pages/                    # one folder per area, ported from resources/js/Pages
    components/               # ported components (shared/, chat/, docs/, …)
    composables/              # moved as is (Monaco, TipTap, markdown, color mode, …)
  e2e/                        # Playwright tests
api/openapi/                  # the spec (source of truth), one YAML per tag
```

**Repository placement: this repository, as `clients/web`.** The spec, the PHP backend and the SPA change
in the same pull request while the contract settles, and CI runs the drift and contract checks on one
commit. The SPA build needs no PHP, so moving it out later (if the Rust backend gets its own repository)
is a `git mv` plus a CI file. Root `package.json` becomes an npm workspace.

**Components are copied on first use, not shared.** When a page is ported, the components it needs move
into `clients/web/src/components` and get their Inertia bits replaced. The old copies stay frozen for the
Inertia pages and are deleted at cutover. Inertia is frozen, so the duplication has no maintenance cost.

### 3.3 Hosting

- **Same origin, static files.** `vite build` writes to `clients/web/dist`. The Docker image copies it
  into `public/` (under `public/next/` during migration, `public/` root at cutover). Caddy gets
  `try_files {path} /index.html` for SPA paths. Self-hosters still run one container on one origin: no
  CORS, no second domain, cookie auth just works.
- **Rust backend:** laravel-rust serves `public/` with tower-http `ServeDir` after routes, plus a
  fallback to `index.html`; the same `dist` drops in. The SPA is backend-agnostic because it only knows
  `/api/v1`, `/api/v1/client-config` and the realtime endpoint the config names.
- **Separate origin is possible, not default.** The client takes an `apiBaseUrl` from build config or
  `client-config`; with bearer mode and a CORS allow-list the same build can be served from a CDN for
  Cloud later.
- **Dev:** `vite` dev server on the project's `dev` URL, proxying `/api`, `/broadcasting`, `/app` (Reverb)
  and `/storage` to the backend, so the dev setup stays same-origin.

### 3.4 Electron and Capacitor later

> **Superseded 2026-12-22.** Desktop is a native Rune app and Capacitor is no longer planned. See
> [Native clients](native-client.md). The PWA row still applies.

The SPA builds unchanged; only the boot config differs:

| Wrapper | Loads | Auth | Realtime | Notes |
|---|---|---|---|---|
| Electron | the bundled `dist` via `app://` (works offline, pinned version) | bearer from the OS keychain (PKCE in a system browser, deep link back) | same adapter, token on the socket auth call | multi-instance contexts (self-host + Cloud) = one token per context |
| Capacitor | bundled `dist` in the WebView | bearer from secure storage | same | APNs/FCM push and biometrics come from plugins; the SPA calls them through a small `platform` interface that no-ops on web |
| PWA | the web build + manifest + service worker | cookie | same | Web Push first (GIN-1756) |

The only SPA rules this needs, from day one: no hardcoded absolute URLs, no reliance on cookies outside
the client's credential strategy, and every native capability behind the `platform` interface.

### 3.5 Dark mode

Unchanged behaviour: the inline boot script (reads `localStorage['color-mode']`, toggles `.dark` and
`.light` on `<html>`) moves from `app.blade.php` into `clients/web/index.html`; `useColorMode.ts` and the
Tailwind `@custom-variant dark` move as they are; Monaco keeps switching between its light and dark
themes. Playwright runs every smoke test in both modes.

### 3.6 Shell structure chosen for the redesign

The port reproduces today's sidebar and pages, but the skeleton is the one the redesign
(GIN-1871: GIN-1759 rail, GIN-1764 three panes, GIN-1866 Home, GIN-1765 mobile) needs:

- **`AppShell` with three named regions:** `rail` (today: workspace switcher, nav, agents list, user
  menu), `main` (`<RouterView>`), and `context` (a named `<RouterView name="context">`, empty and hidden
  in the port). The three-pane layout then becomes a CSS and route-config change, not a rewrite.
- **Nav registry:** today the nav items are hard-coded arrays in `SidebarNav.vue` with fake badges
  (`badge: 3`, `badge: 15`). The SPA reads a typed registry (`shell/nav.ts`: id, label, icon, route,
  section, `badge` as a query). Reordering into Home, Pinned, Agents, People, Channels, Apps and Spaces is
  a registry change. The fake badges are dropped (GIN-1873 asks for that).
- **Workspace-first routes:** `/w/:ws/…`, matching today's URLs. Spaces later nest as
  `/w/:ws/s/:space/{issues,tables,docs,files,artifacts,routines}` without moving existing routes;
  `/w/:ws` becomes Home later (it redirects to chat in the port).
- **Object routes are addressable on their own** (`/w/:ws/tables/:id`, `/w/:ws/approvals/:id`), so the
  object-first and chat-first panes can mount the same page component in `main` or `context`.
- **Mobile:** the shell already switches to a slide-over below `md`; the bottom bar later replaces it in
  the shell only.
- **Design tokens:** the port does not restyle. New shell code uses semantic token classes defined in one
  `tokens.css` mapped onto today's palette, so GIN-1872 can retheme without touching ported pages first.

---

## 4. Migration plan

### 4.1 Running side by side

- The SPA is served at **`/next/`**, with routes `/next/w/:ws/…` that mirror the Inertia URLs. (`/app/*`
  is taken: Caddy proxies it to Reverb.)
- Both UIs share the same session cookie and backend, so a user logged in to one is logged in to the
  other.
- **When a page reaches parity:** its Inertia route becomes a 302 to the `/next` URL (keeping query
  strings), the Inertia page and its props are deleted, and the old components it alone used are deleted
  (GIN-1873's delete-when rule).
- SPA links to pages not yet ported are plain `<a href>` to the Inertia URL (full page load), driven by a
  `ported` flag in the nav registry.
- **At cutover:** the SPA moves from `/next/` to `/`, and `/next/*` redirects to `/*`. Inertia URLs,
  Telegram links and bookmarks keep working because the paths are the same.

### 4.2 Milestones

Effort is in **agent sessions** (one focused session is a few hours, as in the coloring plan) and
includes review and CI waits.

| # | Milestone | Scope | Exit criteria | Sessions | Parallel? |
|---|---|---|---|---:|---|
| M0 | Clean-up | Delete dead UI first so it isn't ported: legacy chat stack, unused shared components, `AuthenticatedLayout` and root Breeze components, `Messages/*` orphans, fake badges (GIN-1873 part 1) | `vue-tsc` and build green; ≈ 7–8k fewer lines | 1 | Yes, with M1 |
| M1 | Contract foundation | `routes/api_v1.php` with path workspace and no session fallback; error envelope and exception handler; cursor pagination helper; `/me`, `/client-config`, `/auth/*`, `/setup`, `/invitations/{token}`, `/realtime/auth`; `config/cors.php`; spec bootstrapped (Scramble once → curated YAML); CI: lint, route drift, response validation, client diff; channel auth fixes (`task.{id}`, user int cast) | `/api/v1` answers for auth, session and workspaces; spec covers every v1 route; the four CI checks are required | 4–5 | 2 sessions (auth + setup ∥ spec + CI) |
| M2 | SPA shell | `clients/web` scaffold; generated client + credential and CSRF middleware; TanStack Query; `useSession`; router with `/next/w/:ws`; AppShell (rail/main/context), nav registry, workspace switcher, command palette, toasts, keyboard shortcuts; realtime adapter (agents, tasks, presence); auth pages (login, register, setup, forgot, reset, verify, confirm, invite); dark mode; Docker stage + Caddy `try_files`; Vitest and Playwright harness with a seeding command | Log in, switch workspace, see the sidebar with live agent status, log out, in both color modes, from the Docker image; Playwright smoke green in CI | 4–5 | 1 (it sets the patterns) |
| M3a | Wave A: read-mostly pages | Activity, Approvals + Show, Org, Calendar, Files, Tasks + Show + Analytics, Agent/Show, Profile/Show; their endpoints moved to v1 conventions and specced | Parity checklist per page (below); Inertia routes redirect; old pages deleted | 5–6 | Yes, 2–3 sessions |
| M3b | Wave B: editors | **Chat** (token streaming, typing, presence, attachments, approvals inline), **Docs** (TipTap, versions, comments, attachments, 409 conflict handling), **Tables** + Show (import/export), **Lists** | Same; streaming and conflict cases covered by e2e tests | 7–9 | Yes, one session per area |
| M3c | Wave C: admin and developer | Settings, Integrations (providers, MCP, Codex OAuth, AI Gateway keys), Routines + Create + Edit (Monaco), Developer Tools and Code Console (Monaco), Profile/Edit (password, delete, email re-verify) | Same | 4–5 | Yes, 2 sessions |
| M3d | Telegram Mini App | Second Vite entry, its four API calls moved to v1 | Opens from a Telegram button on a test bot and completes an approval | 1 | Yes |
| M4 | Cutover and removal | SPA to `/`; delete Inertia (`inertia-laravel`, `@inertiajs/vue3`, `HandleInertiaRequests`, `app.blade.php`), Wayfinder (package, Vite plugin, generated dirs, Docker stage), Breeze web auth routes, unversioned `/api/*`, Dusk tests; update `AGENTS.md`, `CURRENT_STATE.md`, `wayfinder-routing.md` | No PHP view renders the UI; `resources/js` is gone; image builds without the Wayfinder stage; full e2e suite green | 1–2 | No |
| | **Total** | | | **27–34** | |

With M0 and M1 in parallel, then M2 alone, then three sessions at a time through M3, the calendar time
is roughly **9–12 working days**. Spec files split by tag and pages split by area keep parallel sessions
out of each other's way. The one shared hot file is the nav registry, which is tiny.

**Per-page parity checklist** (the "delete when" condition):

1. every action the Inertia page offers works in the SPA;
2. every realtime update it shows still arrives;
3. empty, loading and error states are present;
4. both color modes and the mobile width are checked;
5. the endpoints it uses are in `/api/v1`, follow the conventions and are in the spec;
6. a Playwright smoke test covers the main path;
7. a reviewer compares screenshots of the old and new page.

### 4.3 What is deliberately not in the port

No restyle, no token migration of the ported pages, no new features, no Home, rail or Spaces, no fix of
the public-disk attachments, no bearer tokens or device sessions (GIN-1754), and no event-log stream
(GIN-1755). The port only creates the seams those need.

### 4.4 Testing

| Layer | Tool | What |
|---|---|---|
| Contract | Redocly lint, route-drift check, PHP response validation, Schemathesis | Avok and the published spec agree |
| Unit | Vitest | API client middleware (CSRF, credentials, error mapping), realtime adapter, nav registry, `useApiForm`, cache patches from events |
| Component | Vitest + Vue Test Utils | shared wrappers, chat message list with streaming deltas, approval card, doc conflict banner |
| End-to-end | `@playwright/test` in `clients/web/e2e`, against a seeded backend (`E2E_SEED_CMD`, `php artisan db:seed --class=E2ESeeder` now) | one smoke per page plus the flows: login, setup, invite, chat send and stream, approval answer, doc edit, file upload, table import, dark mode |
| Agent smoke | `playwright-cli -s=browser` against `https://opencompany.<box>.afai.cc/next/…` | each porting session checks its pages by hand before opening the PR |

The Dusk tests stay until their pages are ported and are then deleted with them.

### 4.5 Wayfinder and Inertia at the end

Both are removed in M4. Wayfinder's job (typed URLs and methods from PHP routes) is taken by the
generated OpenAPI client for the API and by named Vue Router routes for navigation. That matches the
2026-11-09 decision that the generated client "replaces Wayfinder over time". It also ends the
environment-dependent Wayfinder output: running `dev wt up` in this worktree regenerated tracked files
with Telescope routes.

---

## 5. Risks and open questions

### Risks

| Risk | Impact | Mitigation |
|---|---|---|
| The contract freezes today's messy shapes, and the Rust backend has to copy them | Rust work grows; the API stays awkward | Fix envelopes and pagination now; mark v1 beta; rename fields per resource when touched; the spec is reviewed per wave |
| Backend and SPA work on the same endpoints in parallel sessions | merge conflicts, drift | one session owns an area end to end (endpoint + spec + page); spec split by tag |
| The Rust rewrite starts before M1 lands and designs its own contract | two contracts | M1 goes first; both plans point at `api/openapi/` as the only contract |
| Porting pages the redesign later deletes (Lists → Issues, Activity and Workload → Home, Org → Team, Chat → messenger) | some throwaway work (~15k lines touched) | port 1:1 with no polish; the alternative (keeping Inertia alive for those) keeps two stacks and blocks deleting Inertia |
| Realtime regressions (streaming, presence, typing) | Chat feels broken | adapter unit tests; e2e test that sends a message and sees `text_delta` frames |
| Same-origin cookie assumptions leak into SPA code | Electron or Capacitor break later | credential strategy in one middleware; CI e2e job also runs the SPA in bearer mode once GIN-1754 exists |
| Two UIs at once confuse users | mixed experience | there are no users yet; redirects make each page live in exactly one UI |
| Public-disk attachments stay public | data exposure | already tracked as an open authorization gap; not made worse by the port |

### Open questions for Rutger (with recommendations)

| # | Question | Recommendation |
|---|---|---|
| Q1 | Port every page 1:1, including those the redesign replaces (Lists, Activity, Org, Chat)? | **Yes.** It is the only way to delete Inertia and Wayfinder completely, and the redesign then edits an SPA instead of replacing two stacks. No polish on those pages. |
| Q2 | Where does the SPA live? | **`clients/web` in this repository** for now, built without PHP so it can move out with a `git mv` once the Rust backend's home is decided. |
| Q3 | How much API cleanup goes into `/api/v1` now? | **Envelopes now, fields when touched.** Errors, pagination, path workspace and Resources per type go in with each wave; full camelCase/snake_case unification waits; v1 stays beta until a native client ships. |
| Q4 | Workspace in the path or in a header? | **Path** (`/api/v1/workspaces/{id}/…`): explicit, cacheable, and no hidden state for Rust to reproduce. |
| Q5 | SPA auth? | **Cookie session now, through `/api/v1/auth/*`; device session tokens (cookie for web, bearer for native) with GIN-1754, before the Rust backend takes over auth.** This needs to be agreed with the Rust plan. |
| Q6 | State library? | **TanStack Query**, no Pinia. |
| Q7 | Client generator? | **openapi-typescript + openapi-fetch**, with a hand-curated spec bootstrapped once by Scramble. |
| Q8 | Order relative to the Rust rewrite? | **Start M0 and M1 now.** The contract is the first deliverable of both plans; the SPA port (M2–M4) runs on PHP and does not wait for Rust. |
| Q9 | Migration URL prefix? | **`/next/`**, dropped at cutover. |

---

## Appendix: page port map

| Inertia page | Wave | Lines (page) | Main dependencies to port |
|---|---|---:|---|
| Activity | A | 418 | activity feed endpoint (limit/offset → cursor) |
| Approvals, Approvals/Show | A | 641 | approvals realtime channel (unused today) |
| Org | A | 204 | Pixi + d3 constellation (`useConstellation`, 714) |
| Calendar | A | 423 | `calendar/*` (1.5k), ICS import/export, feeds |
| Files | A | 345 | `useFileManager`, uploads, downloads |
| Tasks, Tasks/Show, Tasks/Analytics | A | 2,185 | task counts endpoint, `task.{id}` channel auth |
| Agent/Show, Profile/Show | A | 1,216 | `agents/*` (2.4k), memory settings |
| Chat | B | 985 | `chat/*` (8.4k), streaming, typing, presence, attachments |
| Docs | B | 738 | `docs/*` (5.7k), TipTap, 409 conflict |
| Tables, Tables/Show | B | 898 | `tables/*` (1.8k), import/export |
| Lists | B | 400 | `lists/*` (4.2k) |
| Settings | C | 310 | `settings/*` (2.6k), admin-only checks via `me` role |
| Integrations | C | 1,554 | `integrations/*` (2.5k), OAuth popups |
| Routines, Routines/Create, Routines/Edit | C | 1,258 | `routines/*` (1.1k), Monaco, script revision history |
| Developer/Tools, Developer/CodeConsole | C | 991 | Monaco, completions |
| Profile/Edit | C | 419 | `/me` password, delete, email re-verify |
| Auth/* (6), Workspace/Setup, Create, Invite | M2 | 948 | `/api/v1/auth/*`, `/setup`, `/invitations` |
| Telegram/MiniApp | M3d | 901 | second entry, `init_data` |

Lines are the page files only; the component folders they pull in are in the last column.
