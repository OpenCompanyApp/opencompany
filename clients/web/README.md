# OpenCompany web client

The Vue SPA is a standalone npm workspace served by Avok. It uses the
[bundled OpenAPI contract](../../api/openapi/dist/openapi.yaml) and the
[workspace stream](../../docs/architecture/realtime-stream-protocol.md).

## Run locally

- Run `npm ci` and `npm run build` from the repository root. Use
  `dev wt up` to initialize a worktree and `dev run --bg` to start Avok.
  Open the URL from `dev url`.
- Vite proxies backend routes and stream upgrades to `SPA_DEV_BACKEND`,
  defaulting to `http://127.0.0.1:8000`. Set it to the Avok origin if the
  port differs.
- The router reads its mount from `GET /api/v1/client-config`. For a mount
  other than `/`, set Avok's `SPA_BASE_PATH` and the build's
  `VITE_SPA_BASE_PATH` to the same value.
- After editing the OpenAPI contract run `npm run api:bundle` and
  `npm run api:types --workspace @opencompany/web`. Commit both outputs.

The build publishes `public/index.html`, `public/telegram.html` and hashed
files under `public/assets/`. It publishes the chunks before replacing the
entry documents. Avok serves the distribution from `public/` by default,
falls back to `index.html` for SPA navigation and serves the Telegram entry at
`/telegram/mini-app`. At the root mount, legacy `/next/…` bookmarks redirect
permanently with their query string.

## Layout and data

- `src/api/` owns credential strategy, CSRF replay, typed errors and browser forms. Import the generated types for resource data and obtain the API from `useRuntime()`.
- Global queries use a resource prefix such as `['session', 'me']` or `['client-config']`. Workspace resources use `['workspace', id, resource, …]`. Use the membership's workspace **ID** and include any detail ID and normalized filters after the resource name. Define keys once so mutations and subscriptions can update the relevant scope.
- `src/session/` resolves users and memberships and gates navigation. Route parameters carry the workspace slug. `/w/:ws` redirects to the workspace Chat route.
- When a page's script does not load, the router loads that page once in full if the server answers, and shows the error page otherwise. A page with unsaved work uses `onBeforeRouteLeave` to save it or ask first, as Docs does.
- `src/shell/` owns the rail, main view, optional named context view and command palette.

## Realtime

`src/realtime/` exposes `subscribe(topic, params, handler)`. Dispose the
returned function on view or workspace change. Share the topic types in
`topics.ts` and keep wire names, selectors and event normalization in the
transport. When a handler patches cached data, make the patch idempotent and
invalidate entries that have only an event reference. Use `onReconnect` to
refresh affected snapshots through the API. The Stream adapter also calls
this hook after a fresh durable fence, including after an expired cursor.

`ClientConfig.realtime` selects the stream transport and supplies the workspace collection
URL, the authenticated workspace ID and the
[OpenCompany stream v1 contract](../../docs/architecture/realtime-stream-protocol.md).
It prefers WebSocket and falls back to SSE when a WebSocket cannot open.
SSE uses serial command POSTs with the API's XSRF header. The browser uses
same-origin session cookies for both modes.

Each durable subscription resumes from its last applied cursor, replays
through the new fence, then releases buffered live events. Ephemeral
subscriptions start again on reconnect. Run the transport tests with
`npm test --workspace @opencompany/web -- src/realtime`. They use the shared
protocol fixtures with fake WebSocket, EventSource and replay responses.

## Add an area

Create `src/areas/<area>/index.ts` and export `nav` and `routes`. The router mounts
each route as a child of `/w/:ws`, so use relative paths and use named
`components: { default, context }` when a route has a context pane. Export
`nav` items with a unique ID, label, icon, section and the name of the Vue Router
route they open.

Use the wrappers in `src/components/shared/` for area pages.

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
`E2E_SPA_BASE_PATH`. By default Playwright runs `avok e2e:seed` from the
repository root. Run `avok migrate --force` first and put the `avok` binary
on PATH. Set `APP_ENV=testing` and use the same dedicated `DATABASE_URL` for
Avok and the seed command. Set `E2E_SEED_CMD` to override the command. The seed command must provide a verified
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

See the [producer and destination inventory](../../docs/architecture/deep-links.md).
