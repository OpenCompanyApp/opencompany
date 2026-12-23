# API v1 conventions

The API is in beta. The [bundled OpenAPI 3.1 contract](../../api/openapi/dist/openapi.yaml) declares `x-stability: beta`. The backend and the web client use this contract, and Avok integration tests validate responses against its JSON Schema 2020-12 schemas.

## Routes, requests and resources

- Use nouns for collections and explicitly named commands for actions with no resource representation. For example, `GET /api/v1/workspaces/{workspace}/tasks/{task}` reads a task and `POST /api/v1/auth/password/confirm` records password confirmation.
- Use `snake_case` for JSON properties, query keys, request fields and enum values. Use kebab-case for multiword literal URL segments. Use singular path parameter names such as `{workspace}` and `{task}`.
- IDs are opaque JSON strings. Serialize timestamps as ISO 8601 UTC strings ending in `Z`. Serialize real booleans. Document nullable properties explicitly and return their keys with `null` when absent.
- Validate bodies, query parameters and files in the area handler using typed request data. Scope path IDs through the authorized parent and match validation to the OpenAPI constraints.
- Use thin HTTP handlers over domain services and explicit serializable response types. A single resource is returned directly, for example `{"id":"h4a2","name":"Ada"}` for a resource with those two fields.
- Successful reads and updates use `200`. Creation uses `201` with the created resource. Delete and bodyless synchronous commands use `204`, async accept uses `202`. A documented command may return `200` with the result, as invitation acceptance does.

## Workspace scope and authorization

Use `/api/v1/workspaces/{workspace}/…` for tenant resources. The path takes the ID from `Me.memberships`. SPA navigation uses the slug and resolves it to that ID. Avok authorizes the caller's membership before constructing a `WorkspaceScope`. A foreign or missing workspace returns the same 404. The session, headers and first membership never select a workspace for v1.

Within the route group, scope object lookups to the resolved workspace and use the shared authorization engine for domain decisions. The workspace write guard enforces `workspace.write` for unsafe workspace requests. Resource policies still apply after the guard. Use 404 for objects the caller cannot see and return a 403 with the stable reason code for a visible but denied action.

Mark viewer-permitted writes with `x-viewer-allowed: true`, including caller-owned settings, read state, typing, and presence. These operations skip `workspace.write` while keeping authentication, workspace membership, request validation and resource authorization. Channel read markers and typing require `channel.read`, including for direct messages. The authenticated actor supplies the identity for every update. Enforce the caller-owned boundary in the area handler.

Tasks and approvals linked to a channel inherit `channel.read`. Standalone work remains visible within the workspace. Apply the filter before pagination, aggregation, relationship loading or mutation. A concealed parent task is serialized with a null relationship and ID. Search and the command palette use the same Work scope.

Check native UUID syntax before querying a UUID column. A malformed chat response task ID returns 404, like an absent or out-of-scope task. Telegram Mini App v1 details and commands resolve exact target IDs in the signed workspace.

## Errors

An API failure is a JSON object even without an `Accept` header. Clients branch on `code` and use the localized `message` for display. Validation identifies fields with an `errors` map. `next` and `trace_ref` are optional nullable strings for recovery actions and decision traces.

```json
{
  "message": "The name field is required.",
  "code": "validation_failed",
  "errors": {"name": ["The name field is required."]}
}
```

| HTTP status | Common code |
| --- | --- |
| 401 | `unauthenticated` |
| 403 | `forbidden`, `approval_required`, or a visible authorization-engine reason such as `role_read_only` |
| 404 | `not_found`, including concealed resources |
| 409 | `conflict`, including a workspace slug collision |
| 419 | `csrf_mismatch` |
| 422 | `validation_failed` or `invalid_credentials` |
| 429 | `rate_limited`, with `Retry-After` in seconds |
| 500 | `server_error` |

`setup_complete`, `registration_closed` and `email_verification_required` are scoped 403 codes. Document additional codes and relevant headers in each area's OpenAPI operation. A missing model, out-of-scope model and a concealed authorization denial have the same generic 404 body. Expected HTTP error headers survive rendering, including `Allow` for 405 and `Retry-After` for 429.

## Pagination

A list takes `?cursor=<opaque>&limit=25`. Limits are integers from 1 to 100 and default to 25. Choose deterministic ordering with a unique tie-breaker, verify cursor ordering keys before querying, and keep filters and sort fixed while traversing. Invalid cursors return `422 validation_failed`. Clients send the cursor unchanged and treat it as opaque.

```json
{
  "data": [{"id": "workspace-id", "name": "Design", "slug": "design", "icon": null, "color": null}],
  "meta": {"next_cursor": "opaque", "prev_cursor": null, "has_more": true}
}
```

`has_more` indicates a following page. Each cursor is null when its page is unavailable. Use the shared cursor metadata and an area-specific keyset paginator. Return counts through a separately specified operation when the UI needs them.

For SPA queries that need a complete snapshot, use the shared cursor collector. It keeps the original query’s abort signal, forwards cursors unchanged, and rejects a repeated cursor before storing a partial snapshot. Infinite queries stop if the next cursor already appears in the loaded page parameters. Scope query keys through `workspaceKey` and share the key for equivalent reads. A materialized list and infinite pages have distinct cache shapes and keys.

### Filters and sorts

`GET …/tables/{table}/rows` filters and sorts by column. The contract lists the operators of each column type.

- `filter` and `sort` hold JSON, because their rules have a type. `view` takes the ID of a saved view of the table. `filter` adds to the filters of the view and `sort` replaces its order.
- A rule that does not fit the type of its column returns `422 validation_failed` on that rule, such as `filter.0.operator`. It never becomes an empty list. The server looks each column up in the table and binds its ID and every value as parameters.
- Empty cells sort last in both directions. Rows with equal cells keep the default order, newest first, and then follow their ID.
- A cursor carries a fingerprint of the state, search, filters and sorts. With any other combination it returns `422 validation_failed` on `cursor`, and the client starts from the first page. This also happens when someone changes the view that a client is paging through.
- `GET …/tables/{table}/rows/count` takes the same parameters and returns the exact number of rows.

When a column is deleted or gets another type, saved views lose the rules that no longer fit it.

## Sessions and email links

Other clients send a personal access token as `Authorization: Bearer oc_pat_…`. An explicit bearer never falls back to a session. A token is valid in one workspace, and its scopes narrow its owner's permissions.

An app gets such a token through device sign-in, the device authorization grant of [RFC 8628](https://www.rfc-editor.org/rfc/rfc8628):

1. The app calls `POST /auth/device-sign-ins` with a name for itself and the scopes it wants. It gets a secret `device_code` and a short `user_code`, and shows the person the code and the address of the page `{spa}/device`.
2. The person opens that page, signs in if needed, checks the code, chooses a workspace and approves or denies. Only a browser session can answer, never a token.
3. The app polls `POST /auth/device-sign-ins/token` at the given `interval` until it receives the token or an error that ends the sign-in.

Names and meanings follow the RFC. The form follows this API: requests are JSON, starting returns `201`, `scopes` is an array, and an error is the usual envelope with status `400` and the RFC's value in `code`: `authorization_pending`, `slow_down`, `access_denied` or `expired_token`. A generic OAuth library therefore needs a small adapter. The codes last ten minutes and work once. A `429` is the address limit, not a polling answer.

Same-origin clients bootstrap with `GET /api/v1/auth/csrf`. Use credentials on requests, send `Accept: application/json`, and send `X-XSRF-TOKEN` with the URL-decoded `XSRF-TOKEN` cookie on unsafe requests. The session cookie is HTTP-only. Read the XSRF cookie again after login or logout because the server rotates it. Send browser writes from the installation origin. `CORS_ALLOWED_ORIGINS` is a comma-separated allowlist defaulting to empty. CORS applies only to v1 and does not permit credentials.

Forgot-password requests with valid email syntax always return an empty 202 whether an address exists or has recently requested mail. Direct registration is open only while the installation has no workspace. Setup creates the first human and workspace together and closes as soon as a human exists. An active invitation is single-use, expires seven days after issuance, and a signed-in human must match the invited address. Guests with an existing account sign in before accepting.

The SPA defaults to `SPA_BASE_PATH=/`. Reset mail opens `{spa}/reset-password/{token}?email=…`. Verification mail opens the authenticated, signed server URL `/email/verify/{id}/{hash}` and ends at `{spa}/?verified=1`. Invitation notifications use `{spa}/invite/{token}`.

The build publishes `public/index.html`, a separate `public/telegram.html` entry,
and hashed assets under `public/assets/`. Avok serves files and falls back to
`index.html` for browser navigation. At the root mount it permanently redirects
legacy `/next/` URLs with their query strings.

## Mutation retries and record versions

**Idempotent mutations.** Require `Idempotency-Key` on create and command mutations whose retry could create another record or repeat a side effect. Each applicable operation must declare the header as required in the spec before enforcement. The key is an opaque 1–128 character ASCII token from `[A-Za-z0-9._~-]`. Generate a fresh key for a new intent and preserve it on retries. Bind the key to actor, workspace, method and path, and compare the normalized payload. Replay the committed status, body and stable response headers for the same request, without repeating the effect. A changed payload or in-progress duplicate returns `409 conflict`. Apply authentication and authorization on every retry. Document the retry window per operation. Operations that do not declare the header do not require it.

The shared replay parameter gives a 24-hour window. Codex device authorization documents a 15-minute window. Document PATCH requires a key when `save_version` is true. Its fingerprint and the restore-version fingerprint include the submitted `If-Match` token. Telegram Mini App routine runs and recovery commands require a key scoped to the verified linked actor and workspace. Refreshed launch credentials do not change the command fingerprint. Recovery commands return an empty 202 once the job is queued. A diagnostic Telegram delivery is created with 201 and reports the delivery state at acceptance. Read the delivery log for the provider outcome.

Work receipts in `work_request_replays` keep the original status and representation metadata, including `ETag` and `Cache-Control` when present. Responses that issue credentials are encrypted at rest. The helper sorts object fields recursively, preserves array order and streams multipart content into a SHA-256 digest alongside the submitted filename and media type. Scope and authorize references before consulting a receipt, including on retries. The receipt and database writes share a transaction. The database queue joins that commit when it shares the data connection. Other queue connections publish after commit. A new browser intent gets a fresh key, and the transport reuses it if it retries the serialized request. Connection probes, Codex device polling and the live Ollama pull stream have their own request lifecycles.

Chat reaction POST ensures a single row for the message, authenticated actor, and emoji. A new intent returns 201 for insertion or 200 for the existing resource. An optional idempotency key replays the original 200 or 201 response within 24 hours after checking access. Only the committed insertion publishes a realtime update.

For editable records with lost-update protection, return a strong `ETag` encoding the current version, such as `"7"`, and a `version` field if the area needs to carry the value in JSON or realtime. The mutating operation sends `If-Match: "7"`. Check it against the current version in the same transaction as the write. A missing required precondition returns `428 precondition_required`. A stale `If-Match` returns `412 precondition_failed`. A domain-level conflict independent of the HTTP precondition returns `409 conflict`. Return the new version and ETag after the write.

Table rows check `If-Match` per cell. An edit may change a cell when the cell still holds the value from the version in `If-Match`, or already holds the new value. Edits to different cells of a row are merged, and sending a saved edit again succeeds. Otherwise nothing is saved, and the `412` body has the current row and the IDs of the columns in conflict, so a client can show both values. Two rules say who wins:

- **A person's edit wins over an agent's.** It replaces a value that only agents changed since the version it is based on. The row history keeps the agent's value. If another person changed the cell since then, the edit is a conflict.
- **An agent never replaces a value it has not read.** This also holds for an edit that waited for approval, and when the newer value came from another agent. Agents edit rows through the [VFS](vfs.md#writes), which applies the same rule.

Moving a row to the trash and restoring it need no `If-Match`, because the row keeps its cells. Both give the row a new version, and the check for a later edit still sees every change from before.

Documents share an opaque token with the VFS. Each change to the stored document advances its persisted revision as part of the row update, including format and metadata changes.

## File transport

Upload binary data using `multipart/form-data`, with `file` for one file and repeated `files[]` parts for an array. Metadata fields use snake_case, such as `folder_id`. Let the client set the multipart boundary and document per-operation limits, capped by `client-config.uploads.max_file_size_bytes`. The workspace and file permissions are evaluated before any file is persisted.

The download operation serves authorized bytes and publishes the expected `Content-Type` and `Content-Disposition`. An authenticated `POST …/{id}/download-url` returns the shared `DownloadGrant` with an absolute URI and UTC expiration. Issue grants to viewers with the same read permission required for direct download. Serve the grant with `Cache-Control: private, no-store`. The client redeems the full URL as issued within five minutes. Redemption requires a valid signature and current read access for the original issuer, independent of the client's session or bearer credentials.

Document and Chat uploads use private storage. The cookie download checks current access to the owning document or channel. A signed attachment download rechecks that same access for the grant issuer, including staged-file ownership in Chat. Attachment responses use `Cache-Control: private, no-store`. `/storage/` serves avatars only.

A workspace storage disk is local or S3. AWS S3 works as is, and another S3-compatible endpoint must be listed by the operator in `FILES_S3_ENDPOINTS`. SFTP settings can be saved but not connected. Workspace settings permissions apply independently.

SPA code that reads download bytes, such as a file preview, calls the typed API operation with the applicable binary or text parser. This applies the configured API origin, platform credentials and session handling. Use resource or grant URLs for browser navigation where the operation provides them.

## Workspace trash

For files, tables and routines, ordinary DELETE returns 204 after moving the live resource to trash. Normal reads and mutations no longer resolve the trashed resource. The workspace-scoped `GET …/{collection}/trash` returns cursor-paginated trash metadata. `POST …/{id}/restore` restores the same ID and returns 204. `DELETE …/{id}/purge` permanently removes a trash entry and returns 204. The trash commands resolve only trash roots. A folder restore or purge operates on its batch, and separately trashed children retain their own entries.

Files restore to their original folder or to the workspace root if that folder was purged. An original folder still in trash, a name collision, or an unfinished permanent removal yields 409. A failed direct storage purge can be retried through the same endpoint. Trash lists never issue download capabilities.

The workspace write permission and preset both apply. Personal and Team allow trash. Company requires approval to move an item to trash. Personal allows direct purge. Team and Company return `202` with `{approval, approval_url, decision_url, approver_roles, watch_channel}`. Send an `Idempotency-Key`. The committed response replays for 24 hours with the same key. Requests for the same trash entry coalesce on one active approval. A direct 204 completes synchronously. A new request for the removed entry receives 404.

An eligible workspace owner, admin or approver other than the requester decides through the Work endpoint. Refresh the approval when its ID appears in `approval.updated` on the returned channel. Company purge requires two eligible approvers. Team requires one. The first rejection resolves the approval immediately. A purge approval expires after 24 hours. An expired or stale approval returns 409. A restore invalidates that approval for any subsequent deletion of the item. Permanent removal rechecks the requester's and original principal's access. An interrupted approved file purge can resume on the same approval by repeating the approved decision. Once the purge completes, another decision returns 409.

The daily sweep purges Personal trash after 30 days. Team and Company trash remains recoverable and is listed with `expired_awaiting_purge_approval`. Each item or folder batch is available for an explicit purge request. Trash, restore and purge are recorded in the workspace event log. Successful purge also records the original actor, principal and approval in the authorization ledger.

## Approval decisions

Work approval decisions default to the recorded call once. An approved decision can request `run`, `task`, `until` or `always` when the server has pinned the exact call and tied it to the requester's run in the same workspace and channel. Legacy cards and workspace trash approvals accept only a one-time decision. The floor and unknown classes cannot receive exceptions. Purge-class, exposure-widening and structural tools cannot receive `always`.

Only `until` accepts `expires_at`. Send an RFC 3339 instant in UTC with an uppercase `Z`. Missing or invalid expiry fails request validation. The expiry must still be in the future when the server checks the pending approval under the workspace lock. A refused exception leaves the approval pending. The claim, any grant and its `policy_grant.issue` audit change commit together. Run-backed cards report the selected scope, defaulting to `once`. VFS cards show their approval tool in that field.

## Runtime traces

Work and Chat projections redact credential fields recursively and remove recognized credential patterns from strings before exposing trace data. Keep the original stored checkpoint for execution and replay.

## Realtime

Avok advertises `driver: stream` and the workspace URL in `ClientConfig.realtime`.
Use the [OpenCompany stream protocol](realtime-stream-protocol.md) for topic
selectors, wire frames, authorization and cursor replay. Apply public payload
patches idempotently and refresh through the API when an event supplies a
reference or when a subscription needs a fresh snapshot.

## Spec ownership, verification and deprecation

Put one path group in `api/openapi/areas/<area>.yaml` and reuse shared schemas by reference. Register the area under `apps/avok/src/routes/api_v1` and implement its handlers under `apps/avok/src/http/handlers/api_v1`. Run `npm run api:lint` and `npm run api:bundle` and commit the regenerated bundle. The bundle is generated and must be fresh. Resolve conflicts in source YAML and regenerate it. Regenerate the SPA types with `npm run api:types --workspace @opencompany/web`.

Avok integration tests use the shared OpenAPI assertion with the path template, HTTP method and response status. The route drift test checks paths and methods in both directions. The backend-neutral suite runs with `E2E_BASE_URL` set to a disposable server origin and `npm run api:conformance`. It can provision the first workspace through the API. For an existing installation supply fixture credentials in `E2E_TEST_EMAIL` and `E2E_TEST_PASSWORD` and optionally run a backend-owned `E2E_SEED_CMD` before the requests.

To exercise viewer read-state conformance, supply both `E2E_VIEWER_EMAIL` and `E2E_VIEWER_PASSWORD`. Seed a viewer membership with a readable channel and an unread notification in its workspace. The suite updates that fixture through the API.

While in beta, change the spec, the backend and the web client in the same pull request. For a stable operation, preserve existing consumers, mark it `deprecated: true`, document the replacement and announce the retirement date before removal. Include `Deprecation`, `Sunset` and a migration `Link` header when applicable. Put incompatible changes to a stable contract under a new major path version.

## Shared projections

Use `PublicActor` for resource authors and participants. It contains `id`, `type`, `name`, and `avatar_url`. Actor projections may add presence, status, or normalized `agent_type` when needed. Attachment sizes are `size_bytes`.

Use `Timestamp` or `NullableTimestamp` for UTC response properties. Date-only properties keep the `date` format. Chronological cursors validate a real timestamp with a nonzero year and a valid tie-breaker before SQL comparisons or in-memory occurrence paging.

Use an explicit verb for a command that returns an updated parent or an acknowledgement, such as `POST /tasks/{task}/transition` or `POST /routines/{routine}/run`. A history read remains a noun collection such as `GET /routines/{routine}/runs`. A manual routine dispatch acknowledges the count of accepted commands with 202. Runtime records appear in the history after dispatch.
