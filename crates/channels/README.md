# Channel adapters

`opencompany-channels` is framework-free. The `telegram`, `slack` and `discord`
features are enabled by default so workspace CI exercises the adapters. Use
`default-features = false` for the shared types and trait alone. Construct one
`Adapter` per selected connection and store every provider ID under that
connection's namespace.

## App contract

1. Pass the original request body and headers to `verify_and_parse`. An adapter
   can fetch or refresh trusted JWT keys during verification. Treat the response
   as a proposed protocol acknowledgement. Persist the returned batch before
   responding successfully, inside the provider's acknowledgement deadline.
   Verification challenges may return zero events and a response body.
2. Deduplicate using the connection ID and each event's `idempotency_key`.
   Inspect the normalized event to route it and keep the authenticated provider
   payload for replay or provider-specific consumers. Bot and chat actors are
   explicit. Workspace membership and the treatment of non-member content
   belong to the app.
3. Build outbound content after checking workspace access and delivery policy.
   Supply redacted approval summaries, an origin and reason, and opaque
   callback IDs that the app can expire and authorize again. Use the card's
   fallback when a destination lacks buttons. Inspect `capabilities` when
   selecting an operation and handle destination-specific rejections.
4. Schedule retryable operations in the queue. Honor `Error::RateLimited` and
   its optional delay. A network failure can be ambiguous, so delivery
   deduplication belongs to the caller. Split oversized replies into
   separate durable deliveries before sending.

A provider module implements `Adapter` and can expose narrower protocol
operations for app-side setup, diagnostics or actions that have no common
channel operation. Add a Cargo feature and keep provider-dependent libraries
behind it. The app selects the adapter from connection configuration, then
uses the shared trait to verify, render and deliver.

## Telegram

The secret header is verified before reading the update. Each update has one
receipt key. Telegram user IDs, chat IDs and file IDs are opaque to the app.
Normal topics use the message thread ID. Channel direct-message topics have a
separate opaque thread namespace because Telegram uses a different parameter
for those sends. Forum General is sent without a thread parameter. Guest and
inline payloads retain their original wire IDs for dedicated handlers.
Business updates and unfamiliar provider events survive normalization.

The adapter uses Frankenstein's Bot API client over reqwest 0.13. Its HTML
renderer balances tags and escapes text and attributes. A separate MarkdownV2
renderer distinguishes ordinary text, code and link destinations. Task and
record cards use structured content. The legacy renderers cover old plain
card bodies and markdown replies. Approval cards accept display-ready
arguments and never take raw tool-execution context. Keep that redaction in
the app's policy projection. A provider entity error triggers one plain-text
retry. Telegram's “message is not modified” response is a successful edit.
Files use authorized bytes or a document file ID. Downloads resolve
`getFile` on demand and are capped before and during transfer. Drafts are
ephemeral previews in private chats and require a durable final send.

The Mini App exposes distinct bot-token HMAC and third-party Ed25519
verification functions. Select the key and bot ID from connection
configuration and supply trusted time. The app owns replay protection,
workspace identity linking and session issuance.
[Telegram Bot API](https://core.telegram.org/bots/api)
[Telegram Mini App verification](https://core.telegram.org/bots/webapps#validating-data-received-via-the-mini-app)

## Slack

The `slack` feature is enabled by default. Supply the connection's signing
secret and bot token. Set `Config::team_id` for workspace-scoped endpoints
where several installations share a signing secret and `Config::bot_user_id`
to identify bot echoes. Webhooks authenticate the raw POST body and enforce
Slack's five-minute replay window before decoding JSON or forms. Persist the
events before returning the prepared acknowledgement within three seconds.
Event receipts use Slack's event ID. Interactions use the trigger ID when
available and a body hash otherwise. Modal submissions and closures keep
their authenticated view state as provider events. Keep receipt payloads
protected since Slack includes interaction credentials in them.

Message operations use Slack channel IDs and the root `thread_ts`.
`Slack::react` adds or removes reactions on authorized messages. Block Kit
cards include notification text and carry opaque callback IDs in button
values. File uploads reserve an ID, send bytes to Slack's upload host, and
complete the share. Slack returns a file rather than a message timestamp,
so uploads report `Delivered::Done`. Downloads resolve current Slack-hosted
file URLs by ID and honor the caller's byte cap. HTTP 429 responses expose
`Retry-After` without retrying inside the adapter.

The PHP recorder and Rust wire tests use fixtures under
`tests/conformance/slack/`. Set `OPENCOMPANY_SLACK_TEST_BOT_TOKEN` to opt
into a read-only `auth.test` smoke test.

[Slack request verification](https://docs.slack.dev/authentication/verifying-requests-from-slack/)
[Interaction acknowledgements](https://docs.slack.dev/interactivity/handling-user-interaction/)
[Slack file transfers](https://docs.slack.dev/messaging/working-with-files/)
## Discord

The adapter is gateway-free by itself: it receives Discord's signed
interactions over HTTP and sends through the Bot REST API. Regular messages
and reactions never arrive over HTTP. An app that needs them hosts a gateway
connection and posts each dispatch back to the webhook endpoint (see
[Gateway bridge](#discord-gateway-bridge)). Chatogrator ships that bridge as a
PHP command, so this module implements only its receiving contract.

**Inbound.** Nothing is parsed before `X-Signature-Ed25519` is verified with
the application's Ed25519 public key over `X-Signature-Timestamp` plus the raw
body, and the timestamp is within five minutes of the receiving clock. PHP had
no replay window. The returned response is the acknowledgement Discord expects
within three seconds: `PING` gets `PONG`, slash commands are deferred with type
5, components with type 6, and autocomplete gets an empty choice list. Modal
submits defer with type 6 when attached to a message and type 5 otherwise. Persist the returned events, then send that response.

Slash commands become `Command` events whose text is the typed line, nested
subcommands included. Buttons and select menus become `Button` events:
`interaction_id` is the interaction token, the handle follow-ups are
authorized by; `action` is the `custom_id`; selected values stay in the
payload. The app must protect the token as a credential in persisted events
and exclude it from logs. Modal submits have no neutral event and survive as `Provider` events
with the provider kind `modal_submit`. Attachments become file references
whose `file_id` is the signed CDN URL. `download` follows only that origin and
never sends the bot token there.

**Follow-ups.** Deferring a command leaves Discord's "thinking" message. Answer
it through the token within fifteen minutes: `Outbound::Acknowledge` with the
token and plain text replaces that message, `edit_original` replaces it with
any content, and `follow_up` posts a new message. PHP deferred every command
and then replied with a normal channel message, which left Discord's
"application did not respond" state behind.

**Outbound.** Calls use `Authorization: Bot …`; follow-up webhooks use the
interaction token alone. A thread is a channel of its own, so a `Destination`
that names a `thread` sends to the thread; PHP posted to the parent channel.
`start_thread` and `create_thread` return such a destination. Reactions
address a Unicode emoji or `name:id`. Files go up as multipart with a
`payload_json` part. Text is rendered from semantic content with every
markup, mention, timestamp and link opener escaped, and every text send
carries `allowed_mentions` with an empty parse list, so echoed user text
cannot ping anyone. Cards become one embed with inline fields plus action
rows: callback buttons use the secondary style and the fallback URL becomes a
link button. Every embed, button and length limit is checked when the
operation is prepared, before any request. Link previews are suppressed unless
`show_link_preview` is set. `Stream` is unsupported.

**Rate limits.** The adapter never sleeps or retries. A 429 becomes
`Error::RateLimited` with the body's `retry_after`, falling back to
`Retry-After` or `X-RateLimit-Reset-After`. The latest typed `RateLimit`
per bucket identifier is available through `rate_limits()`. A bucket
identifier can be shared across resources. `global_rate_limit()` reports
the last global 429, including its scope and delay, even without a bucket. An invalid bot token surfaces as `Error::Unauthorized`, so the queue
can stop: each 401 counts against Discord's invalid-request limit.

### Gateway bridge

The bridge is an app process, one per bot application. It opens
`wss://gateway.discord.gg/?v=10&encoding=json` and sends `IDENTIFY` with the
bot token and its intents: `GUILD_MESSAGES` (1 << 9),
`GUILD_MESSAGE_REACTIONS` (1 << 10) and the privileged `MESSAGE_CONTENT`
(1 << 15), which must also be enabled in the developer portal. It heartbeats
at the interval from `HELLO`, with jitter on the first beat. When a heartbeat
goes unacknowledged or Discord asks it to, it reconnects and `RESUME`s with
the session id from `READY` and the last sequence number, so Discord replays
what was missed; after `INVALID_SESSION` it waits one to five seconds. The
session id and sequence live in memory, so the process restarts cleanly.

For each dispatch it is configured to forward, the bridge posts to the app's
own webhook endpoint:

```text
POST <webhook URL>
X-Gateway-Source: discord-gateway
X-Gateway-Secret: <the connection's gateway secret>

{ "type": "gateway_event", "event": "MESSAGE_CREATE", "data": { … } }
```

The adapter checks the secret in constant time and normalizes
`MESSAGE_CREATE`, `MESSAGE_UPDATE`, `MESSAGE_DELETE`,
`MESSAGE_REACTION_ADD` and `MESSAGE_REACTION_REMOVE`. Other events are
acknowledged without events, and a connection without a gateway secret
rejects every forwarded event. Run the bridge as a trusted internal caller: it
vouches for having seen real Discord traffic, and the webhook route must stay
unreachable without the secret.

A gateway dispatch has no delivery id, so receipt keys are derived from the
content: the message id for creates and deletes, the edit timestamp for edits,
and message, user and emoji for reactions. They survive the replay after a
`RESUME`. A reaction key repeats when the same user re-applies the same emoji, so
callers using these fallback keys should scope reaction receipts to their
replay window.

[Discord interactions](https://docs.discord.com/developers/interactions/overview)
[Discord gateway](https://docs.discord.com/developers/events/gateway)
[Discord rate limits](https://docs.discord.com/developers/topics/rate-limits)

## Additional modules

The following wire mappings come from the locked Chatogrator v1.2.0
adapters. The Rust modules should implement the authentication checks
required by each provider.

| Module | Inbound verification and acknowledgement | Outbound and capabilities |
| --- | --- | --- |
| Microsoft Teams | Verify Bot Framework JWTs using the provider's OpenID metadata and rotating signing keys. Validate signature, issuer, app-ID audience, lifetime, channel endorsements and the signed service URL binding before accepting activities. Return synchronous invoke responses where the protocol requires them. Chatogrator's JWT-shaped-token check was a placeholder. | Acquire OAuth client-credentials tokens for `https://api.botframework.com/.default`. Send activities to the verified connector service URL under `/v3/conversations/{id}/activities`. Update with PUT and delete with DELETE on the activity ID. Use Adaptive Cards, including the `application/vnd.microsoft.card.adaptive` attachment type. |
| Google Chat | Verify Google-signed bearer tokens for the configured audience and sender. For Workspace Events, authenticate the Pub/Sub push identity separately, decode its envelope, and deduplicate by delivery/event ID. Chatogrator's Chat event dispatch and Pub/Sub decoder provide the payload mappings. | Use service-account OAuth with the Chat scope. Address spaces and message/thread resource names as opaque identifiers, and use Chat API create/patch/delete plus `cardsV2` and text fallback. Register for event types that the chosen Chat or Workspace Events integration actually emits. |
| GitHub | Verify `X-Hub-Signature-256` over raw bytes and deduplicate with `X-GitHub-Delivery`. Normalize issue/PR comments and other events as source events. | The event-source connection may disable sends. Where comment writes are enabled, Chatogrator uses REST issue-comment endpoints with bearer credentials, repo identity plus issue/PR number, and Markdown fallback. |
| Linear | Verify `Linear-Signature` using HMAC-SHA256 over raw bytes, reject stale signed `webhookTimestamp`, and use the delivery ID for deduplication. Map issue and comment events. | For comment writes use the GraphQL comment create/update/delete mutations with the configured API credential and Markdown fallback. Store issue IDs as opaque identifiers. |

[Chatogrator v1.2.0 reference](https://github.com/OpenCompanyApp/chatogrator/tree/v1.2.0/src/Adapters)

## Conformance

The PHP recording instructions here apply to the [pre-cutover revision](https://github.com/OpenCompanyApp/opencompany/blob/3575b2ee0bbcf6a053485eb453b3512977b1e7b6/README.md).

`tests/Feature/Conformance/TelegramWireTest.php` runs the existing PHP
classifier, message/media renderers, card/approval renderers, Mini App
verifier and Bot API service with `Http::fake`. It checks the snapshots
under `tests/conformance/telegram/`. Regenerate explicitly with
`RECORD_TELEGRAM_CONFORMANCE=1 vendor/bin/phpunit tests/Feature/Conformance/TelegramWireTest.php`.
The recorder stops at the wire boundary before PHP receipt writes, agent
dispatch, policy decisions, notification routing, and VFS capture.

`tests/Feature/Conformance/DiscordWireTest.php` does the same for
Chatogrator's Discord adapter, with payloads shaped like Discord's API
reference: the sodium signature verifier, the webhook entrypoint through a
real unqueued `Chat`, the text and card renderers, and the Bot REST calls. It
checks the snapshots under `tests/conformance/discord/`, whose README lists
the recorded defects and the fixed behavior. Regenerate explicitly with
`RECORD_DISCORD_CONFORMANCE=1 vendor/bin/phpunit tests/Feature/Conformance/DiscordWireTest.php`.
This recorder also stops before PHP dispatch jobs and ChatBridge routing.

Run each adapter's suite from the repository root with
`cargo test -p opencompany-channels --features telegram --locked`,
`cargo test -p opencompany-channels --features discord --locked` and the same
commands with `,serde_json/arbitrary_precision` added. Default features also
exercise Slack. Setting
`OPENCOMPANY_TELEGRAM_TEST_BOT_TOKEN`, or `OPENCOMPANY_DISCORD_TEST_BOT_TOKEN`,
`OPENCOMPANY_DISCORD_TEST_APPLICATION_ID` and
`OPENCOMPANY_DISCORD_TEST_PUBLIC_KEY`, opts into a read-only `getMe` or
`GET /users/@me` smoke test. The standard test suite uses fixture tokens and
local responses.

## Microsoft Teams

The `teams` feature implements public-cloud Bot Framework Connector activities.
Use `OpenIdKeys` for Microsoft metadata and rotating signing keys, and
`ClientCredentials` for the Connector OAuth scope. An adapter serves one
trusted connector service URL. Configure the full regional URL from the
installation and keep that route with its conversation references. The JWT's
service URL must match the activity and the configured connector, and the
signing key must endorse `msteams`.

Top-level sends use the conversation activities route. A destination with a
thread ID uses the Teams reply-chain route. `SendOptions::reply_to` can reply
to one activity when the destination has no thread. Calls support edit,
delete and typing. Adaptive Cards use Execute actions with Submit fallbacks.
Persist the callback receipt before returning the invoke response. The
adapter enforces a 100 KiB activity limit. Stream and file operations are
unavailable.

[Bot Framework Connector authentication](https://learn.microsoft.com/bot-framework/rest-api/bot-framework-rest-connector-authentication)
[Teams reply chains](https://learn.microsoft.com/microsoftteams/platform/bots/how-to/conversations/agent-chat-threads)

## Google Chat

The `google-chat` feature implements Google Chat API interaction webhooks.
Choose `Audience::ProjectNumber` for the Chat system service account's JWTs,
or `Audience::EndpointUrl` for Google OIDC ID tokens. Set the exact audience
from the Chat app settings. Configure the bot's Chat user resource for
membership events. Workspace Events Pub/Sub and Workspace add-on envelopes
use separate webhook contracts.

Use `synchronous_reply` to prepare a response to a verified interaction
within Google's response window. For background delivery, use `Adapter::deliver`
with a service-account `TokenSource` that returns tokens for `CHAT_BOT_SCOPE`.
Store fully qualified space, message and thread resource names. Prefix an
application-owned thread key with `key:`. Key-based sends can create a thread,
and explicit thread names require an existing thread. Cards use `cardsV2`
with text fallback. The adapter enforces a 32,000-byte message limit.
Typing, streaming and file operations are unavailable.

[Google Chat request verification](https://developers.google.com/workspace/chat/verify-requests-from-chat)
[Google Chat message delivery](https://developers.google.com/workspace/chat/create-messages)

### Teams and Google Chat conformance

The two features are enabled by default. Local tests use Chatogrator
message projections and signed RSA test vectors. Regenerate the recorded
PHP projection with
`RECORD_TEAMS_GOOGLE_CHAT_CONFORMANCE=1 vendor/bin/phpunit tests/Feature/Conformance/TeamsGoogleChatWireTest.php`.
Run Rust tests from the repository root with `cargo test -p opencompany-channels --locked`
and `cargo test -p opencompany-channels --features serde_json/arbitrary_precision --locked`.

The opt-in Teams smoke test requests an OAuth token using
`OPENCOMPANY_TEAMS_TEST_APP_ID`, `OPENCOMPANY_TEAMS_TEST_APP_SECRET` and an
optional `OPENCOMPANY_TEAMS_TEST_TENANT`. The Google Chat smoke test reads a
space with `OPENCOMPANY_GOOGLE_CHAT_TEST_ACCESS_TOKEN` and
`OPENCOMPANY_GOOGLE_CHAT_TEST_SPACE`.
