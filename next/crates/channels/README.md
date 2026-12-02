# Channel adapters

`opencompany-channels` is framework-free. The `telegram` feature is enabled
by default so workspace CI exercises the adapter. Use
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

## Additional modules

The following wire mappings come from the locked Chatogrator v1.2.0
adapters. The Rust modules should implement the authentication checks
required by each provider.

| Module | Inbound verification and acknowledgement | Outbound and capabilities |
| --- | --- | --- |
| Discord | Validate the Ed25519 signature from `X-Signature-Ed25519` over `X-Signature-Timestamp` plus the original body. Handle interaction ping and return the appropriate acknowledgement or deferred response within three seconds. Regular messages and reactions arrive over Gateway v10. Authenticate forwarded Gateway events separately and deduplicate by originating event or stable dispatch ID. | Use `Authorization: Bot …` for channel-message, thread, typing and multipart attachment REST calls. Use the interaction token only for follow-up responses. Render text with mention settings and action cards with embeds and components. Preserve snowflakes as strings. |
| Microsoft Teams | Verify Bot Framework JWTs using the provider's OpenID metadata and rotating signing keys. Validate signature, issuer, app-ID audience, lifetime, channel endorsements and the signed service URL binding before accepting activities. Return synchronous invoke responses where the protocol requires them. Chatogrator's JWT-shaped-token check was a placeholder. | Acquire OAuth client-credentials tokens for `https://api.botframework.com/.default`. Send activities to the verified connector service URL under `/v3/conversations/{id}/activities`. Update with PUT and delete with DELETE on the activity ID. Use Adaptive Cards, including the `application/vnd.microsoft.card.adaptive` attachment type. |
| Google Chat | Verify Google-signed bearer tokens for the configured audience and sender. For Workspace Events, authenticate the Pub/Sub push identity separately, decode its envelope, and deduplicate by delivery/event ID. Chatogrator's Chat event dispatch and Pub/Sub decoder provide the payload mappings. | Use service-account OAuth with the Chat scope. Address spaces and message/thread resource names as opaque identifiers, and use Chat API create/patch/delete plus `cardsV2` and text fallback. Register for event types that the chosen Chat or Workspace Events integration actually emits. |
| GitHub | Verify `X-Hub-Signature-256` over raw bytes and deduplicate with `X-GitHub-Delivery`. Normalize issue/PR comments and other events as source events. | The event-source connection may disable sends. Where comment writes are enabled, Chatogrator uses REST issue-comment endpoints with bearer credentials, repo identity plus issue/PR number, and Markdown fallback. |
| Linear | Verify `Linear-Signature` using HMAC-SHA256 over raw bytes, reject stale signed `webhookTimestamp`, and use the delivery ID for deduplication. Map issue and comment events. | For comment writes use the GraphQL comment create/update/delete mutations with the configured API credential and Markdown fallback. Store issue IDs as opaque identifiers. |

[Chatogrator v1.2.0 reference](https://github.com/OpenCompanyApp/chatogrator/tree/v1.2.0/src/Adapters)

## Conformance

`tests/Feature/Conformance/TelegramWireTest.php` runs the existing PHP
classifier, message/media renderers, card/approval renderers, Mini App
verifier and Bot API service with `Http::fake`. It checks the snapshots
under `tests/conformance/telegram/`. Regenerate explicitly with
`RECORD_TELEGRAM_CONFORMANCE=1 vendor/bin/phpunit tests/Feature/Conformance/TelegramWireTest.php`.
The recorder stops at the wire boundary before PHP receipt writes, agent
dispatch, policy decisions, notification routing, and VFS capture.

Run the suite from `next/` with
`cargo test -p opencompany-channels --features telegram --locked` and
`cargo test -p opencompany-channels --features telegram,serde_json/arbitrary_precision --locked`.
Setting `OPENCOMPANY_TELEGRAM_TEST_BOT_TOKEN` opts into a read-only `getMe`
smoke test. The standard test suite uses fixture tokens and local responses.
