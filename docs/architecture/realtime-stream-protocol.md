# OpenCompany realtime stream v1

`opencompany.stream/v1` is the workspace-scoped realtime contract for the SPA, Electron,
mobile and `oc`. The workspace event log is the durable source. The gateway lives in the app binary and serves
WebSocket and SSE. It uses the API authorization engine and exposes recovery through the versioned
events API. This specifies the gateway for GIN-1755. The wire crate in this change is framework-free.

## Connection and authentication

All routes below are under `/api/v1/workspaces/{workspace}`.

| Purpose | Contract |
|---|---|
| WebSocket, preferred | Upgrade `GET /stream` with `Sec-WebSocket-Protocol: opencompany.stream.v1`. Each message in either direction is one UTF-8 JSON text frame. Reject binary messages. WebSocket fragmentation is transparent to the codec. |
| SSE, fallback | `GET /stream?protocol=opencompany.stream%2Fv1` with `Accept: text/event-stream`. Send each server frame as a named `oc_stream` event with one compact JSON `data:` line and a terminating blank line. Use no SSE `id:` fields. Disable proxy buffering and shared caching. |
| SSE commands | `POST /stream/{connection_id}/commands` with one client frame as `application/json`. A `202` means the gateway accepted the command for processing. The response frame arrives on SSE. Send POSTs serially in each client connection. |
| Replay | `GET /events?topic={encoded-json}&after={cursor}&through={cursor}&limit={n}`. Details below. |

The SPA selects this transport when `ClientConfig.realtime` is `{ driver: "stream", url }`.
The public config supplies the workspace collection URL, normally `/api/v1/workspaces/`.
Resolve the URL against the configured API origin, then append the selected workspace ID and
`/stream` as path segments. Use HTTP(S) for SSE and switch to WS(S) for the corresponding
upgrade. The client offers the version at connect time. Reject unsupported versions before upgrade with
HTTP 400 and the API error code `unsupported_version`. Upon success, the first server frame is
`hello` with `protocol`, `workspace_id`, a random `connection_id`, and positive heartbeat
interval and timeout values in milliseconds. There is no client hello. Keep a separate connection
per instance, workspace and credential context. The SSE control POST must reach the instance
of the gateway holding that connection. A multi-instance deployment needs route affinity for SSE
and its command POSTs. If a node disappears, reconnect anywhere and recover from the log.

Authenticate the request and authorize the path workspace before opening the stream. The web
SPA uses the first-party session cookie from `/api/v1/auth/*`. Require a same-origin browser
`Origin` for cookie-authenticated upgrades and control POSTs. Apply the API's CSRF controls to
cookie-authenticated POSTs (`X-XSRF-TOKEN` from the `XSRF-TOKEN` cookie) and enforce same-origin or the API's explicit allowed-origin policy on
stream and replay GETs. GIN-1754 adds bearer personal/device and approved host credentials.
Native clients send `Authorization: Bearer …` at connection and on API calls. A browser without
a WebSocket header API can use the cookie or fetch-based SSE with bearer headers. Never put
credentials or CSRF tokens in URLs or frame bodies. Bind control POSTs to the opening workspace,
identity and session/token, even when the caller knows a valid connection ID. Paths to absent or
inaccessible connections return the same 404. Reject a request with ambiguous credential context.

Keep the session/token effective for the connection's lifetime. Revalidate expiry and revocation
before delivery and when processing commands or heartbeats, and close on authentication loss.
Personal bearer authority is the user's permissions intersected with token scopes. Host credentials
can only access the approved host and capabilities. Agent on-behalf-of permissions remain the
intersection enforced by the API engine. [Native auth and waitable operations](api-first-client-split.md#2-authentication-for-native-apps-and-oc)

## Frames and typed topics

Every frame carries a snake_case `type`. A `subscribe` carries a connection-local
`subscription_id`, a `topic` object with a `name` and selectors, and an optional `after`
cursor for durable topics. The receipt is `subscribed`. Durable lanes have a `through` fence in
that receipt. An `unsubscribe` carries the ID and gets `unsubscribed`. Serialize lane changes
with delivery. The acknowledgement is queued before the first frame in that lane, and no old
delivery for the ID may follow `unsubscribed`. Use a new ID when changing selectors. Keep IDs
unique among active subscriptions. Reject `after` on an ephemeral topic with `invalid_frame`.
WS has one serialized inbound command path. On SSE, process
commands in POST acceptance order and use a reconnect if a POST's outcome is uncertain.

Topic names and parameter shapes map one-to-one to the SPA's typed topic calls. For example,
`subscribe('chat.message.created', { channelId }, handler)` selects
`{"name":"chat.message.created","channel_id":"…"}`. IDs are case-sensitive 1–128 byte ASCII
strings starting with an alphanumeric character and continuing with alphanumerics, `_` or `-`.
Workspace comes from the authenticated URL. Event types are at most 128 bytes and contain at least
two dot-separated segments matching `[a-z][a-z0-9_]*`. There are no wildcard or prefix strings.
An omitted task or approval ID selects all readable events in its family. All other selectors
match exactly. The matcher consumes concrete routes derived by the app from trusted domain
metadata. An event can match multiple active subscriptions, once per lane.

### PHP-to-v1 mapping

The table covers the eight original channel patterns and the task-specific channel authorized
during the SPA port. The app has eight `ShouldBroadcast` classes and a direct agent reply path
with six wire event names. `App.Models.User.{id}` is the framework notification channel and
has no producer among those app classes. [Pusher wire appendix](../../api/openapi/realtime.yaml)

| PHP channel | Broadcast event or presence callback | SPA topic and selectors in v1 | Delivery and client effect |
|---|---|---|---|
| `chat.{channelId}` | `MessageSent` | `chat.message.created` + `channel_id` | Durable `message.posted`. Patch from authorized summary or refresh the channel messages. |
| `chat.{channelId}` | `typing` (`TypingIndicator`) | `chat.typing` + `channel_id` | Ephemeral `typing`. Replace the user's typing state. |
| `chat.{channelId}` | `stream_start`, `text_start`, `text_delta`, `text_end`, `stream_end`, `stream_failed` | `chat.reply.stream` + `channel_id` | Ephemeral reply preview. The v1 kind `reasoning_delta` is an additional display-safe summary update. |
| `workspace.{workspaceId}.online` | `App\Events\UserPresenceUpdated` and Echo `here`, `joining`, `leaving` | `workspace.presence` | Ephemeral `presence_snapshot`, `presence_upsert`, `presence_remove`. |
| `workspace.{workspaceId}.tasks` | `TaskUpdated` | `task.updated` | Durable task lifecycle. Refresh the workspace's task queries. |
| `task.{taskId}` | `TaskUpdated` | `task.updated` + `task_id` | The same lifecycle entries, filtered to the authorized task. |
| `workspace.{workspaceId}.agents` | `AgentStatusUpdated` | `agent.status.updated` | Durable `agent.status.updated`. Update or refresh the agent summary. |
| `workspace.{workspaceId}.approvals` | `App\Events\ApprovalCreated` | `approval.updated` with optional `approval_id` | Durable lifecycle including `approval.created` and `approval.resolved`. Refresh the queue or wait on one approval. |
| `notifications.{userId}` | `App\Events\NotificationCreated` | `notification.created` | Durable `notification.created` for the authenticated recipient in this workspace. |
| `App.Models.User.{id}` | Laravel convention `Illuminate\\Notifications\\Events\\BroadcastNotificationCreated` | `notification.created` | Same recipient-scoped mapping if an interim adapter uses framework notifications. |
| `workspace.{workspaceId}.vfs` | `VfsObjectChanged` | `object.changed` | Durable committed object invalidations including VFS writes. Refresh readable objects from the API. |

`object.changed` also routes committed native object changes and change-set items. Expose a
readable object ID/version or canonical by-ID reference in the event projection when needed for
cache invalidation. The same rule applies to Docs, Tables, Issues, Artifacts and Files.

`run.updated` selects `run_id` and carries typed activity and terminal run state, including
an ask's associated run. `change_set.updated` selects `change_set_id` and carries change-set
lifecycle and results. `approval.updated` with `approval_id` supports approval waits. Subscribe
and read the current authorized status after receiving the fence so a terminal state that committed
before subscription is observable. A wait completes on the terminal API status or its durable
event. `computer.frame` selects `computer_id` and carries ephemeral `frame_ready` signals.
`workspace.event` selects one exact `event_type` and routes all readable log entries of that
type, including connection, routine, budget, Home activity and new object events. It uses the
same per-event authorization as specialized topics.

## Durable envelope and authorization

An `event` has `subscription_id`, `cursor` and `event`. The inner object is also the envelope
returned in replay entries. It represents the [workspace event log](../planning/connections-events-routines.md#2-events).
Use this projection for client reads.

| Field | Wire meaning |
|---|---|
| `id`, `workspace_id` | Stable event ID and workspace ID, strings. |
| `type` | Namespaced event type stamped by the producer. |
| `source`, `source_ref` | Source name and optional safe reference to the connection, channel, internal domain or scheduler. |
| `subject` | Optional VFS path or canonical record reference, in the producer's domain. |
| `actor` | Object with `type` and optional `id`. Types are `human`, `agent`, `connection`, `system`, `form_visitor`, `host`. |
| `occurred_at`, `recorded_at` | RFC 3339 UTC timestamps with uppercase `T` and `Z`, optionally with one to nine fractional digits. Occurrence time and first durable log write time respectively. |
| `idempotency_key` | Optional producer dedupe key if safe to disclose. Event ID is the client's delivery dedupe key. |
| `payload` | Optional untrusted JSON. Render as data, and treat as untrusted in prompts. |
| `causality_id`, `depth`, `parent_event_id` | Root chain ID, nonnegative hop count and optional readable parent event link. |
| `run_id` | Optional related run if readable by this subscriber. |

Optional fields are omitted by the canonical encoder. Field-level projection strips private
references and secrets, including external idempotency keys that carry sensitive values. Publish
bounded summaries or API references and fetch large data through the API. If a protected subject
cannot be established from trusted metadata, fail closed. For deletes, preserve the governing
scope in the trusted log metadata and evaluate current access to that scope. Authorization uses
current workspace membership and the subject's governing Space or policy and applies the same
engine to notifications, run activity, object changes and ephemerals. Audience-bound events like
notifications also require the specific recipient. A scoped subscription whose target is absent or
inaccessible gets the same `forbidden` response.

Authorize at subscribe time and again for each delivery and replay request. Apply current policy
at dispatch, including events queued while a subscriber had a previous grant. Invalidate queued
projections when access changes and honor revocation before subsequent dispatch. Per-entry checks
apply everywhere, including broad subscriptions, payload references, replay and ephemeral
snapshots. Filtered entries produce no item, tombstone or per-event error. When a subscriber's
access expands, refresh newly readable state through the API. Their earlier cursor records progress
under the earlier authorization decision.

## Cursor order, resume and gap detection

Each log generation has a persisted namespace. Clients treat cursors as opaque strings scoped to
one instance, workspace and generation, and store progress per exact topic and identity.
The v1 server encoding is `v1.` plus 32 lower-case hex digits for the 16-byte namespace, a dot,
and 16 lower-case hex digits for the unsigned position. Lexical order within a generation agrees
with numeric order. Position zero is the initial fence. Tokens are position markers. Access always
requires fresh authorization. Use a new namespace when rebuilding or restoring a log that no
longer has the same history.

Assign monotonically increasing workspace positions in commit order, under a transactional
per-workspace lock held through commit. For example, reserve the position with a transactional
update of a workspace counter row in the same transaction that writes the event. A plain database
sequence can allocate 17 to an uncommitted transaction after 18 has already become visible in the
scan. That would lose 17 permanently. Commit domain effects and the log entry before acknowledging
the write. Put `pg_notify` in the same transaction, or wake the scanner after commit.
LISTEN/NOTIFY payloads are capped at 8,000 bytes. Notifications carry only an event ID and wake
the scanner. Each process holds one listener and scans committed rows ordered by position.
Scan at startup, after listener reconnect and periodically (default 5 seconds) to cover lost
notifications. Never deliver out of order based on notification arrival.

For a **fresh** subscribe, capture a committed high-water position `F` and install the live scan
starting strictly after `F`. Register the lane before observing the fence, or catch up
from the log on installation, so a commit racing the subscription is observed exactly once
on a healthy lane. Enqueue `subscribed` with `through: F` first. Fetch the current API snapshot
after the acknowledgement when bootstrapping a cache, buffer new frames until the snapshot is applied
and reconcile using idempotent invalidations or resource versions. Events at or before `F` are
represented by the snapshot. Its API read must observe commits through `F`.

For a **resume** subscribe, send the last fully applied cursor `A` in `after`. The server validates
the workspace log namespace, retained range and current committed position, then sets a new
fence `F` and starts live delivery strictly after it. Use the same race-free installation as
fresh subscribe. Meanwhile the client buffers live durable frames for that lane and:

1. Requests `GET /events` with the same topic (one URL-encoded compact topic JSON object),
   `after=A`, `through=F` and optional `limit` (default 25, maximum 100). Skip the call
   when `A == F`. Replay is exclusive of `after` and inclusive of `through`.
2. Applies `data` in ascending order. Each item has `cursor` and `event`. The response
   `meta.through` echoes `F`. While `meta.has_more` is true, `meta.next_cursor` is the last
   position scanned on that page and must advance while staying below `F`. Repeat with
   `after=meta.next_cursor`, including for empty pages. A terminal page has `has_more: false`
   and `next_cursor: null`, and covers the scan through `F`. `prev_cursor` is always null.
   The server may bound raw rows scanned per page and stop before its response byte limit,
   even with fewer than `limit` results.
3. Advances its stored position only after processing all entries covered by that position.
   After replay, drains buffered live frames in order and continues from there. Deduplicate
   by event ID within the lane when replay overlaps prior processing. Use idempotent handlers
   across overlapping topics and reconnects. Delivery is at least once within retention when
   the client resumes from its last applied cursor.

In a live lane, ordered `event` frames advance the position after successful application.
A `checkpoint` with the lane ID and a cursor can advance it across fully scanned ranges
with no matching authorized items. Emit checkpoints only following every earlier readable match
in the same ordered outbound queue. For a lane in replay, apply neither live events nor live
checkpoints until replay through `F` finishes. Do not treat arithmetic discontinuities or
a skipped position as a gap. Other topics, filtered events and unused positions can all be
interleaved. Use position tokens and fences only to track progress.

Real gaps are detected by a disconnect or heartbeat failure, a server `gap` or `slow_consumer`
error, an expired cursor or a malformed ordering/fence in a response. An identical redelivery can
be ignored by lane cursor and ID. Treat a conflicting or out-of-order frame on an active connection
as a gap and reconnect from last applied progress. The server must never silently skip a durable
match. When retention prunes rows, record the highest pruned position in the same transaction.
Any `after` below this floor may miss history. Return `cursor_expired`, including on a later
replay page if pruning raced the replay. If the scanner falls behind the floor, invalidate
affected lanes. A reset log generation also returns `cursor_expired`; a cursor from a foreign
workspace or in the future returns `invalid_cursor`. If scope cannot be safely distinguished
for a foreign or retired namespace, return `invalid_cursor` with `resnapshot`. Both require
fresh subscribe and API snapshot, clearing the expired progress. Replay uses HTTP 422 for invalid
inputs or cursors, HTTP 410 for `cursor_expired`, and the API auth/error envelope.

SSE reconnection uses the same subscribe and replay flow. Ignore `Last-Event-ID`. Automatic
EventSource retries open a new connection, so the adapter must use its new `hello` and reinstall
subscriptions. It must not reuse a control URL from the closed connection.

## Ephemeral streams

An `ephemeral` frame carries `subscription_id`, `stream_id`, `seq` and a typed `update`
tagged by `kind`. There is no event-log cursor, replay or persistence. Sequences are positive
32-bit integers, start at 1 per stream, increase by one per eligible update before any dropping
or coalescing, and never wrap. Rotate the stream ID before exhaustion. For authorized presence,
the sequence is assigned to the filtered subscription view. IDs are unique within a connection
lifetime for each lane.

- **Agent reply:** Within `chat.reply.stream`, use one preview stream per attempt, beginning with
  `stream_start` (run and agent IDs). `text_start`, `text_delta` and `text_end` correlate by
  `segment_id`. `reasoning_delta` carries only producer-approved display summaries and a segment
  ID. `stream_end` and `stream_failed` end the preview. The client can join mid-attempt, but
  renders an assembled preview only after the start arrives. The committed message and durable
  run status reconcile the preview. Correlate final delivery using the envelope's `run_id`
  and ignore later preview updates for a run that already reached its durable terminal state.
- **Typing:** Within `chat.typing`, use one stream per visible user/channel. `typing` sets
  `is_typing` and identifies the user. Clear on disconnect or after six seconds without refresh
  (interim and v1 adapter may share this timer).
- **Presence:** Within `workspace.presence`, start with one or more bounded `presence_snapshot`
  frames in one new stream, including an empty complete page for an empty roster. Atomically
  replace the local roster on `complete: true`, followed by ordered `presence_upsert` and
  `presence_remove`. Only send a removal for a roster entry previously delivered to that lane.
  Capture a roster and boundary together and queue changes after its snapshot.
  Reconnect or resubscribe for a fresh roster if sequence continuity is lost.
- **Computer:** Within `computer.frame`, `frame_ready` carries a `frame_id`. Fetch image or
  other frame material via the authorized computer session API. Refresh latest state on loss.
  Control actions use the governed API.

Discard duplicate or stale ephemeral updates. A missing sequence invalidates any partially
assembled preview or presence snapshot. Typing and frame signals replace the previous state,
so the latest signal can be used after skipping older ones. A disconnect clears volatile state.
If the final preview update was lost, reconcile on the durable result or refresh the run status.
Replay always covers the durable lane only.

Use bounded in-memory dispatch in the app on a single node. When producers and subscribers are
in separate processes, use private authenticated app-to-app forwarding for volatile frames and
presence lifecycle, with bounded queues and no retry spool. The app binary can host that internal
route and route to configured peers. Do not store ephemeral payloads in the event table or send
them through PostgreSQL NOTIFY. A node failure may lose previews. The durable scanner remains
independent of this forwarding path.

## Heartbeats, limits and errors

Default `hello` advertises a 20,000 ms heartbeat interval and a 10,000 ms timeout. The gateway
sends an application `ping` with a nonce every interval and expects a matching `pong` within the
timeout after send. Only one ping is outstanding. WS control ping/pong is independent. A client
reconnects if it has no server traffic for interval plus timeout, or cannot complete a pong.
Servers close stalled connections. Clients reconnect with bounded jittered backoff and refresh
credentials when indicated.

V1 caps client frames at 8 KiB and server frames at 64 KiB of UTF-8 JSON before transport framing.
Apply inbound limits before or during buffering, including WebSocket fragmentation and the SSE
POST body. Limit each connection to 128 active subscriptions and 20 commands per second with
a burst of 40. Bounding outbound memory per connection to 1 MiB and 256 queued frames, whichever
comes first, covers both transports. Reserve space or close the connection on overflow. Coalesce
or drop volatile updates before delaying durable ones. Sequence holes make such drops visible
on the next update. If a durable frame cannot be queued or written in 10 seconds, signal
`slow_consumer` if possible and close. A projected event that exceeds the frame cap must become a
bounded reference event retaining the same ID and cursor. The client should also bound buffers
while replaying and reconnect from fully applied progress if limits are reached.

Error frames carry stable `code`, display-safe `message`, machine-readable `action` and an
optional `subscription_id`. No error echoes raw input, tokens or unseen object metadata.

| Code | Recovery action | Effect |
|---|---|---|
| `unsupported_version` | `upgrade_client` | Handshake rejection. |
| `invalid_frame`, `frame_too_large` | `none` | Reject the command. Invalid WS transport framing may close the connection. |
| `unauthorized` | `refresh_credentials` | Reject handshake or close connection. |
| `forbidden` | `none` | Reject or close the addressed lane. A workspace access loss closes the connection. |
| `invalid_cursor`, `cursor_expired` | `resnapshot` | Reject or invalidate the lane. Start fresh and fetch current state. Malformed JSON cursor strings fall under `invalid_frame`. |
| `duplicate_subscription`, `unknown_subscription`, `subscription_limit`, `rate_limited` | `none` | Reject the command. Existing lanes remain active. |
| `gap`, `slow_consumer`, `heartbeat_timeout`, `unavailable` | `reconnect` | Close connection and resume. If history has expired, send `cursor_expired` instead where possible. |

Pre-stream HTTP errors and replay/POST request errors use API v1's error envelope. Use
`unauthenticated` (401) for missing or expired HTTP credentials, `csrf_mismatch` (419)
for CSRF rejection, and `not_found` (404) for an absent or concealed HTTP resource.
An authenticated, accepted SSE command that fails semantically returns its error on the stream. Treat closure without an error
frame as a recoverable disconnect. For WebSocket, close with 1000 on normal completion, 1002 on
invalid transport framing, 1008 on authentication or authorization loss, and 1013 for retryable
overload when a close frame can be sent.

## Versioning and SPA integration

Within v1, optional fields, topics and domain event types may be added. Ignore unknown optional
fields and dispatch unknown domain event types as generic invalidations or advance past them.
New protocol frame variants, semantic changes to existing frames, changed enum values within a
variant, and breaking envelope or cursor changes require a negotiated new version. Unsupported
protocol frames are explicit failures because dropping one could corrupt resume state.
The schema directory contains JSON Schema 2020-12 contracts for client commands, server frames
and event replay pages. Regenerate with `cargo run -p opencompany-stream --example export_schema`
from `next/`. Gateway validation also depends on state and limits described here.

The SPA's `realtime` module retains one typed-topic interface and its TanStack Query handlers.
Change the transport adapter file to encode selectors (including camelCase API arguments into
snake_case wire fields), demultiplex frames by lane, and implement reconnect, replay and ephemeral
state. Keep event payload normalization and the decision between patch and invalidate in that
boundary, so components consume the same callback shape. The interim Echo/Pusher adapter
already supports the subscription lifecycle, cache patch/invalidation, typing, presence roster and
changes, and the reply preview lifecycle. Those behaviors carry over. Interim reconnect refreshes
queries and resubscribes to presence and chat, covering missed current UI state. Durable replay,
host/device bearer auth, new event families and waitable operation subscriptions arrive at the v1
gateway and API, with GIN-1754 owning credentials.

## Worked exchange

The following abridged exchange uses the exact frame vocabulary. Complete, machine-validated
frames and envelopes are in [the conformance examples](../../tests/conformance/stream/examples).

1. Open a WebSocket on `GET /api/v1/workspaces/ws-1/stream` with the v1 subprotocol. The server
   responds with `{"type":"hello","protocol":"opencompany.stream/v1","workspace_id":"ws-1","connection_id":"conn-1","heartbeat_interval_ms":20000,"heartbeat_timeout_ms":10000}`.
2. Send `{"type":"subscribe","subscription_id":"messages","topic":{"name":"chat.message.created","channel_id":"general"}}`.
   The server responds with `subscribed` through `v1.12121212121212121212121212121212.0000000000000010`.
   The next committed authorized message arrives as `event` for `messages` at position
   `…0011`, with ID `event-17`, subject `message-17` and event type `message.posted`.
3. If the client disconnects before applying that event, re-open and subscribe with the
   last applied `after` cursor `v1.12121212121212121212121212121212.0000000000000010`.
   A new `subscribed` fence of `v1.12121212121212121212121212121212.0000000000000013`
   starts live delivery above that fence. The client GETs `/events` with the encoded
   topic JSON, `after` ending in `0010` and `through` ending in `0013`. The replay page
   contains `event-17` and `meta.has_more: false`. Apply it before releasing buffered live
   frames. If instead the client had already applied `event-17`, it could start at `0011`,
   and an empty replay page with `meta.has_more: false` also completes replay.
4. In a separate live exchange, subscribe to `chat.reply.stream` with `channel_id: "general"` on lane `reply`. The server
   acknowledges without `through`. The preview stream `preview-91` sends `stream_start` for
   `run-4`, `reasoning_delta`, `text_start`, then
   `{"type":"ephemeral","subscription_id":"reply","stream_id":"preview-91","seq":4,"update":{"kind":"text_delta","segment_id":"answer-1","delta":"Here is the draft."}}`.
   `text_end` and `stream_end` follow. The durable `message.posted` for the same run replaces
   the preview with the committed message.
5. On SSE the same frames arrive, for example
   `event: oc_stream` followed by
   `data: {"type":"ping","nonce":"ping-1"}` and a blank line. Reply with
   `{"type":"pong","nonce":"ping-1"}` in the control POST.
