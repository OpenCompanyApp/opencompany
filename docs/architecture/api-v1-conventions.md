# API v1 conventions

**Stability** is beta. The [bundled OpenAPI 3.1 contract](../../api/openapi/dist/openapi.yaml) declares `x-stability: beta`. PHP is the first implementation. The SPA and the Laravel for Rust rewrite use the same contract. OpenAPI 3.1 supports JSON Schema 2020-12 nullability and discriminated response variants. PHP feature tests validate those schemas with Opis.

## Routes, requests and resources

- Use nouns for collections and explicitly named commands for actions with no resource representation. For example, `GET /api/v1/workspaces/{workspace}/tasks/{task}` reads a task and `POST /api/v1/auth/password/confirm` records password confirmation.
- Use `snake_case` for JSON properties, query keys, request fields and enum values. Use kebab-case for multiword literal URL segments. Use singular path parameter names such as `{workspace}` and `{task}`.
- IDs are opaque JSON strings. Serialize timestamps as ISO 8601 UTC strings ending in `Z`. Serialize real booleans. Document nullable properties explicitly and return their keys with `null` when absent.
- Validate bodies, query parameters and files in `App\Http\Requests\V1` FormRequests. Use validated data and scope path IDs through the authorized parent. Use `V1Request` for body and multipart requests, `EmptyRequest` for operations with no inputs, and `CursorRequest` for a standard list. Match schema constraints to request rules.
- Use thin `App\Http\Controllers\Api\V1` controllers over domain services. Encode objects using `App\Http\Resources\V1` JsonResources, based on `V1Resource`. A single resource is returned directly, for example `{"id":"h4a2","name":"Ada"}` for a resource with those two fields.
- Successful reads and updates use `200`. Creation uses `201` with the created resource. Delete and bodyless synchronous commands use `204`, async accept uses `202`. A documented command may return `200` with the result, as invitation acceptance does.

## Workspace scope and authorization

Use `/api/v1/workspaces/{workspace}/…` for tenant resources. The path takes the ID from `Me.memberships`. SPA navigation uses the slug and resolves it to that ID. The resolver queries the caller's memberships before binding `currentWorkspace` for the request. A foreign or missing workspace returns the same 404. The session, headers and first membership never select a workspace for v1.

Within the route group, scope object lookups to the resolved workspace and use `AuthorizationService` for domain decisions. The workspace write guard enforces `workspace.write` for unsafe workspace requests. Resource policies still apply after the guard. Use 404 for objects the caller cannot see and return a 403 with the stable reason code for a visible but denied action.

Mark operations that update only the caller's read state, typing or presence with the operation-level extension `x-viewer-allowed: true`. These operations skip `workspace.write` while keeping authentication, workspace membership, request validation and resource authorization. Channel read markers and typing require `channel.read`, including for direct messages. The authenticated actor supplies the identity for every update. PHP declares the exemption in the route action, and the route contract test checks those declarations against the bundle.

Mark an operation that only Avok serves with the operation-level extension `x-implementation: avok`. PHP has no route for it. PHP's route contract test (`tests/Feature/Api/V1/RouteContractTest.php`) and viewer write guard test skip these operations, and Avok's contract tests cover them. The SPA must not call such an operation unless the current backend advertises it. When the SPA first adds UI for one, add an additive `features: string[]` capability list to `ClientConfig` (Avok lists its features, PHP lists none) and hide the UI when the feature is absent. Never use a build-time flag. At the Rust cutover, when PHP is deleted, remove every `x-implementation` marker and this paragraph.

Tasks and approvals linked to a channel inherit `channel.read`. Standalone work remains visible within the workspace. Apply the filter before pagination, aggregation, relationship loading or mutation. A concealed parent task is serialized with a null relationship and ID. Search and the command palette use the same Work scope.

Check native UUID syntax before querying a UUID column. A malformed chat response task ID returns 404, like an absent or out-of-scope task. Telegram Mini App v1 details and commands resolve exact target IDs in the signed workspace. Prefix shortcuts belong to the legacy Telegram interface.

For behavior available only in Avok on an operation served by both runtimes, put `x-implementation: avok` inside the extension that describes that behavior. For example, `x-decision-quorum` describes multi-approver decisions. The PHP route still implements the common request and response shape.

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

`has_more` indicates a following page. Each cursor is null when its page is unavailable. Use `CursorResourceCollection` with a resource class and a keyset paginator. Return counts through a separately specified operation when the UI needs them.

For SPA queries that need a complete snapshot, use the shared cursor collector. It keeps the original query’s abort signal, forwards cursors unchanged, and rejects a repeated cursor before storing a partial snapshot. Infinite queries stop if the next cursor already appears in the loaded page parameters. Scope query keys through `workspaceKey` and share the key for equivalent reads. A materialized list and infinite pages have distinct cache shapes and keys.

## Sessions and email links

Same-origin clients bootstrap with `GET /api/v1/auth/csrf`. Use credentials on requests, send `Accept: application/json`, and send `X-XSRF-TOKEN` with the URL-decoded `XSRF-TOKEN` cookie on unsafe requests. The session cookie is HTTP-only. Read the XSRF cookie again after login or logout because the server rotates it. On PHP, stateful requests have an installation-matching Origin or Referer. `CORS_ALLOWED_ORIGINS` is a comma-separated allowlist defaulting to empty. CORS applies only to v1 and does not permit credentials.

Forgot-password requests with valid email syntax always return an empty 202 whether an address exists or has recently requested mail. Direct registration is open only while the installation has no workspace. Setup creates the first human and workspace together and closes as soon as a human exists. An active invitation is single-use, expires seven days after issuance, and a signed-in human must match the invited address. Guests with an existing account sign in before accepting.

The SPA defaults to `SPA_BASE_PATH=/`. Reset mail opens `{spa}/reset-password/{token}?email=…`. Verification mail opens the authenticated, signed server URL `/email/verify/{id}/{hash}` and ends at `{spa}/?verified=1`. Invitation notifications use `{spa}/invite/{token}`.

The PHP distribution publishes `public/spa.html`, a separate `public/telegram.html` entry, and hashed assets under `public/app-assets/`. Caddy serves existing static files and routes unmatched URLs through Laravel. Laravel serves the entry for browser routes and permanently redirects the retired `/next/` mount, preserving the original query. The PHP development server uses the same fallback.

## Mutation retries and record versions

**Idempotent mutations.** Require `Idempotency-Key` on create and command mutations whose retry could create another record or repeat a side effect. Each applicable operation must declare the header as required in the spec before enforcement. The key is an opaque 1–128 character ASCII token from `[A-Za-z0-9._~-]`. Generate a fresh key for a new intent and preserve it on retries. Bind the key to actor, workspace, method and path, and compare the normalized payload. Replay the committed status, body and stable response headers for the same request, without repeating the effect. A changed payload or in-progress duplicate returns `409 conflict`. Apply authentication and authorization on every retry. Document the retry window per operation. M1 endpoints do not require the header.

The shared replay parameter gives a 24-hour window. Codex device authorization documents a 15-minute window. Document PATCH requires a key when `save_version` is true. Its fingerprint and the restore-version fingerprint include the submitted `If-Match` token. Telegram Mini App routine runs and recovery commands require a key scoped to the verified linked actor and workspace. Refreshed launch credentials do not change the command fingerprint. Recovery commands return an empty 202 once the job is queued. A diagnostic Telegram delivery is created with 201 and reports the delivery state at acceptance. Read the delivery log for the provider outcome.

PHP keeps deployed 201 receipts in `work_request_replays`. New receipts keep the original status and representation metadata, including `ETag` and `Cache-Control` when present. Responses that issue credentials are encrypted at rest. The helper sorts object fields recursively, preserves array order and streams multipart content into a SHA-256 digest alongside the submitted filename and media type. Scope and authorize references before consulting a receipt, including on retries. The receipt and database writes share a transaction. The database queue joins that commit when it shares the data connection. Other queue connections publish after commit. A new browser intent gets a fresh key, and the transport reuses it if it retries the serialized request. Connection probes, Codex device polling and the live Ollama pull stream have their own request lifecycles.

Chat reaction POST ensures a single row for the message, authenticated actor, and emoji. A new intent returns 201 for insertion or 200 for the existing resource. An optional idempotency key replays the original 200 or 201 response within 24 hours after checking access. Only the committed insertion publishes a realtime update.

For editable records with lost-update protection, return a strong `ETag` encoding the current version, such as `"7"`, and a `version` field if the area needs to carry the value in JSON or realtime. The mutating operation sends `If-Match: "7"`. Check it against the current version in the same transaction as the write. A missing required precondition returns `428 precondition_required`. A stale `If-Match` returns `412 precondition_failed`. A domain-level conflict independent of the HTTP precondition returns `409 conflict`. Return the new version and ETag after the write. M1 profile edits do not define a version precondition.

Documents share an opaque token with the VFS. Each change to the stored document advances its persisted revision as part of the row update, including format and metadata changes. During the revision migration, clients with a cached pre-migration token must refresh before saving.

## File transport

Upload binary data using `multipart/form-data`, with `file` for one file and repeated `files[]` parts for an array. Metadata fields use snake_case, such as `folder_id`. Let the client set the multipart boundary and document per-operation limits, capped by `client-config.uploads.max_file_size_bytes`. The workspace and file permissions are evaluated before any file is persisted.

The download operation serves authorized bytes and publishes the expected `Content-Type` and `Content-Disposition`. An authenticated `POST …/{id}/download-url` returns the shared `DownloadGrant` with an absolute URI and UTC expiration. Issue grants to viewers with the same read permission required for direct download. Serve the grant with `Cache-Control: private, no-store`. The client redeems the full URL as issued within five minutes. Redemption requires a valid signature and current read access for the original issuer, independent of the client's session or bearer credentials.

Document and Chat uploads use private storage. The cookie download checks current access to the owning document or channel. A signed attachment download rechecks that same access for the grant issuer, including staged-file ownership in Chat. Attachment responses use `Cache-Control: private, no-store`. Historical attachment paths under `/storage/` no longer serve uploads.

Workspace storage disk operations and connection tests share the same egress policy. S3 validates and pins the destination of every signed HTTP request and disables transport redirects and proxies. SFTP connects to an approved literal address. The operator can allow specific private hosts or IP ranges with `WORKSPACE_STORAGE_ALLOWED_PRIVATE_TARGETS`. Workspace settings permissions apply independently.

SPA code that reads download bytes, such as a file preview, calls the typed API operation with the applicable binary or text parser. This applies the configured API origin, platform credentials and session handling. Use resource or grant URLs for browser navigation where the operation provides them.

## Workspace trash

For files, tables and routines, ordinary DELETE returns 204 after moving the live resource to trash. Normal reads and mutations no longer resolve the trashed resource. The workspace-scoped `GET …/{collection}/trash` returns cursor-paginated trash metadata. `POST …/{id}/restore` restores the same ID and returns 204. `DELETE …/{id}/purge` permanently removes a trash entry and returns 204. The trash commands resolve only trash roots. A folder restore or purge operates on its batch, and separately trashed children retain their own entries.

Files restore to their original folder or to the workspace root if that folder was purged. An original folder still in trash, a name collision, or an unfinished permanent removal yields 409. A failed direct storage purge can be retried through the same endpoint. Trash lists never issue download capabilities.

The workspace write permission and preset both apply. Personal and Team allow trash. Company requires approval to move an item to trash. Personal allows direct purge. Team and Company return `202` with `{approval, approval_url, decision_url, approver_roles, watch_channel}`. Send an `Idempotency-Key`. The committed response replays for 24 hours with the same key. Requests for the same trash entry coalesce on one active approval. A direct 204 completes synchronously. A new request for the removed entry receives 404.

An eligible workspace owner, admin or approver other than the requester decides through the Work endpoint. Refresh the approval when its ID appears in `approval.updated` on the returned channel. The current policy engine models one approver for Company as well as Team. Company quorum requires a policy engine extension. A purge approval expires after 24 hours. An expired or stale approval returns 409. A restore invalidates that approval for any subsequent deletion of the item. Permanent removal rechecks the requester's and original principal's access. An interrupted approved file purge can resume on the same approval by repeating the approved decision. Once the purge completes, another decision returns 409.

The daily sweep purges Personal trash after 30 days. Team and Company trash remains recoverable and is listed with `expired_awaiting_purge_approval`. Each item or folder batch is available for an explicit purge request. Trash, restore and purge are recorded in the workspace event log. Successful purge also records the original actor, principal and approval in the authorization ledger.

## Approval decisions

Work approval decisions default to the recorded call once. An approved decision can request `run`, `task`, `until` or `always` when the server has pinned the exact call and tied it to the requester's run in the same workspace and channel. Legacy cards and workspace trash approvals accept only a one-time decision. The floor and unknown classes cannot receive exceptions. Purge-class, exposure-widening and structural tools cannot receive `always`.

Only `until` accepts `expires_at`. Send an RFC 3339 instant in UTC with an uppercase `Z`. Missing or invalid expiry fails request validation. The expiry must still be in the future when the server checks the pending approval under the workspace lock. A refused exception leaves the approval pending. The claim, any grant and its `policy_grant.issue` audit change commit together. Run-backed cards report the selected scope, defaulting to `once`. VFS cards show their approval tool in that field.

## Runtime traces

Work and Chat projections redact credential fields recursively and remove recognized credential patterns from strings before exposing trace data. Keep the original stored checkpoint for execution and replay.

## Realtime

The bundle includes the [realtime appendix](../../api/openapi/realtime.yaml) as `x-realtime`. It lists topic templates, access rules, exact wire event names and payload fields. PHP advertises `driver: reverb` in ClientConfig and signs guarded subscriptions through `POST /api/v1/realtime/auth`. That operation takes the Pusher form fields `socket_id` and `channel_name` and returns `auth` and, on presence topics, `channel_data`.

Keep Echo and Pusher behind the SPA adapter. PHP emits the versioned frames listed in the appendix. Internal events still drive chat bridges and runtime listeners, and their legacy payloads are no longer broadcast. The Rust backend advertises `driver: stream` and its URL for the OpenCompany stream protocol (GIN-2783).

Work's Reverb notifications carry only a refresh flag. Workspace subscribers can hold different channel memberships, so refresh through the API to get the caller's visible records and totals. Task-specific subscriptions also require current visibility of the task when signing.

## Spec ownership, verification and deprecation

Put one path group in `api/openapi/areas/<area>.yaml` and reuse shared schemas by reference. Route files in `routes/api_v1/<area>.php` are included at the API root. Files in `routes/api_v1/workspace/<area>.php` enter after the authenticated workspace guard. Both loaders automatically discover new area files. Run `npm run api:lint` and `npm run api:bundle` and commit the regenerated bundle. The bundle is generated and must be fresh. Resolve conflicts in source YAML and regenerate it. M2 owns TypeScript client generation.

Feature tests use `Tests\Support\AssertsOpenApi` with the path template, HTTP method and expected status. The route drift test checks paths and methods in both directions. The backend-neutral suite runs with `E2E_BASE_URL` set to a disposable server origin and `npm run api:conformance`. It can provision the first workspace through the API. For an existing installation supply fixture credentials in `E2E_TEST_EMAIL` and `E2E_TEST_PASSWORD` and optionally run a backend-owned `E2E_SEED_CMD` before the requests.

To exercise viewer read-state conformance, supply both `E2E_VIEWER_EMAIL` and `E2E_VIEWER_PASSWORD`. Seed a viewer membership with a readable channel and an unread notification in its workspace. The suite updates that fixture through the API.

While beta, coordinate changes with SPA and Rust owners in the same PR and record the migration in the spec. For a stable operation, preserve existing consumers, mark it `deprecated: true`, document the replacement and announce the retirement date before removal. Include `Deprecation`, `Sunset` and a migration `Link` header when applicable. Put incompatible changes to a stable contract under a new major path version.

## Shared projections

Use `PublicActor` for resource authors and participants. It contains `id`, `type`, `name`, and `avatar_url`. Actor projections may add presence, status, or normalized `agent_type` when needed. Attachment sizes are `size_bytes`.

Use `Timestamp` or `NullableTimestamp` for UTC response properties. Date-only properties keep the `date` format. Chronological cursors validate a real timestamp with a nonzero year and a valid tie-breaker before SQL comparisons or in-memory occurrence paging.

Use an explicit verb for a command that returns an updated parent or an acknowledgement, such as `POST /tasks/{task}/transition` or `POST /routines/{routine}/run`. A history read remains a noun collection such as `GET /routines/{routine}/runs`. A manual routine dispatch acknowledges the count of accepted commands with 202. Runtime records appear in the history after dispatch.
