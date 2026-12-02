# OpenCompany web client

The Vue SPA is a standalone npm workspace. Its server contract is the bundled
OpenAPI document and the realtime appendix under `api/openapi/`. The Laravel
and Rust backends can serve the same build.

## Run locally

- From the repository root, install with `npm ci`. Use `npm run build --workspace @opencompany/web` to build the SPA without PHP.
- `dev wt up` and `dev up` build and serve the SPA. Open `/` on the worktree URL. Old `/next/…` addresses permanently redirect with their query string. A saved `/next` mount setting is treated as `/` at build time and by the PHP backend.
- The workspace's `dev` script is Vite with a backend proxy. Set `SPA_DEV_BACKEND` to the backend origin and include the Vite origin's host and port in the backend's stateful domains for cookie auth.
- The router gets its base from `GET /api/v1/client-config`. It defaults to `/`. Set both `SPA_BASE_PATH` on the backend and `VITE_SPA_BASE_PATH` at build time for installations using a different mount. The build publishes under that subdirectory of `public/`.
- Run `npm run api:bundle` then `npm run api:types --workspace @opencompany/web` after editing an OpenAPI area. Commit both generated files. Regenerate on conflicts.

The build publishes the main entry as `public/spa.html` and the Telegram entry as
`public/telegram.html`. Hashed files live in `public/app-assets/`. Keeping the entry
name distinct lets both Caddy and the PHP development server serve existing
assets directly and send deep links through Laravel, which serves the entry
with `Cache-Control: no-cache`. Caddy caches existing hashed assets for one year.
The publish step copies hashed files before replacing the entry documents so
an in-progress build cannot publish references to missing chunks.

For asset-only builds that omit the Laravel front controller, the publisher
writes a static distribution to `public/next` with `index.html`, `telegram.html`
and `assets/`. The Avok image copies this directory into its root document
directory. Laravel builds reserve the `/next` URL for permanent redirects.

## Layout and data

- `src/api/` owns credential strategy, CSRF replay, typed errors and browser forms. Import the generated types for resource data and obtain the API from `useRuntime()`.
- Global queries use a resource prefix such as `['session', 'me']` or `['client-config']`. Workspace resources use `['workspace', id, resource, …]`. Use the membership's workspace **ID** and include any detail ID and normalized filters after the resource name. Define keys once so mutations and subscriptions can update the relevant scope.
- `src/session/` resolves users and memberships and gates navigation. Route parameters carry the workspace slug. `/w/:ws` redirects to the workspace Chat route.
- `src/shell/` owns the rail, main view, optional named context view and command palette.

## Realtime

`src/realtime/` exposes `subscribe(topic, params, handler)`. Dispose the
returned function on view or workspace change. Share the topic types in
`topics.ts` and keep wire names, selectors and event normalization in the
transport. When a handler patches cached data, make the patch idempotent and
invalidate entries that have only an event reference. Use `onReconnect` to
refresh affected snapshots through the API. The Stream adapter also calls
this hook after a fresh durable fence, including after an expired cursor.

`ClientConfig.realtime.driver` selects Reverb or Stream. Reverb keeps Echo and
Pusher behind its adapter. Stream uses the configured workspace collection
URL, the authenticated workspace ID and the
[OpenCompany stream v1 contract](../../docs/architecture/realtime-stream-protocol.md).
It prefers WebSocket and falls back to SSE when a WebSocket cannot open.
SSE uses serial command POSTs with the API's XSRF header. The browser uses
same-origin session cookies for both modes. Native bearer authentication
will need a header-capable stream opener.

Each durable subscription resumes from its last applied cursor, replays
through the new fence, then releases buffered live events. Ephemeral
subscriptions start again on reconnect. Run the transport tests with
`npm test --workspace @opencompany/web -- src/realtime`. They use the shared
protocol fixtures with fake WebSocket, EventSource and replay responses.

## Add an area

Create `src/areas/<area>/index.ts` and export `nav` and `routes`. The router mounts
each route as a child of `/w/:ws`, so use relative paths and use named
`components: { default, context }` when a route has a context pane. Export
`nav` items with an ID, label, icon, section and a named destination. Reuse an
unique ID and reference the corresponding Vue Router route by name.

Use the ported wrappers in `src/components/shared/` for area pages.

- Actions and input: Button, Checkbox, Input, SearchInput, Select
- Menus and overlays: ConfirmDialog, ContextMenu, DropdownMenu, Modal, Popover, Slideover, Tooltip
- Feedback and identity: AgentAvatar, AppToast, Badge, Icon, PresenceRow, Skeleton, WorkspaceIcon

`src/composables/` includes color mode, media queries, markdown, highlighting and
toasts. Markdown sanitization lives in `src/utils/sanitize.ts`.

## Icons

Use the shared `Icon` with a full name such as `ph:check`. Keep full names
in nav and status maps so the generator can find dynamic choices. From
`clients/web`, run `npm run icons:generate` and commit `icons.generated.ts`.
The generator reads the installed `@iconify-json/*` packages and includes
the glyphs referenced in the SPA. For built-in glyph names supplied through
API responses, update `scripts/api-icon-names.mjs`. Vitest checks that the
subset is current.

The shared component uses Iconify's offline entry point. The API provider is
disabled, and a name outside the bundle renders empty.

## Verify

Run `npm run typecheck --workspace @opencompany/web`, `npm run lint --workspace @opencompany/web`
and `npm test --workspace @opencompany/web`.

Run the Playwright smoke with `npm run e2e --workspace @opencompany/web` against
a running backend with built assets. Set `E2E_BASE_URL` and, when needed,
`E2E_SPA_BASE_PATH`. By default Playwright runs the Laravel base and area seeders
through `migrate:fresh` in the dedicated `E2E_DB_DATABASE` ending in `_e2e`.
Run the backend against the same dedicated database. To use another backend
or seeding method, set `E2E_SEED_CMD`. The seed command must provide a verified
`owner@example.test` with password `Fixture-password-2026`, membership in
`test-workspace` (Test Workspace) and an idle Test Agent. Playwright runs the
same workflow twice, with light and dark system preferences. Import `test`
from `./fixtures` in specs so every browser run checks for egress beyond the
application and the realtime origin advertised by `client-config`.

## Deep links

Use a named route with a path parameter for existing details (tasks, approvals,
agents, people, tables and routine editors). For a selection within an area,
use that area's query parameter. Docs uses `document`. Chat uses `channel` and
accepts `message` to locate a message inside that channel. `dm` and `agent`
resolve a participant to a canonical channel. Task status filters use `status`. The standalone Telegram Mini App
uses `workspace_id`, `panel`, and `target_id` and preserves its launch fragment.

An explicit object link keeps its selection on reload. When the target is missing
or inaccessible, show the area's unavailable state. Write the new selection to
the URL when the user switches objects. Use the bare area URL for its default view.
Use the router's resolved href in the browser and `SpaLinks` on the server so
generated links follow the installation's base path.

See the [producer and destination inventory](../../docs/architecture/spa-deep-link-audit.md).
