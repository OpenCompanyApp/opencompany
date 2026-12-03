# Discord wire conformance fixtures

Recorded by `tests/Feature/Conformance/DiscordWireTest.php` from the Discord
pieces of Chatogrator v1.2.0: `DiscordAdapter`, `DiscordCrypto`,
`DiscordFormatConverter`, `DiscordCardRenderer` and the package's unqueued
`Chat` dispatcher. Payloads follow the shapes of Discord's API reference. Every
token, key, ID and signature is synthetic. The Ed25519 key pair is derived from
a fixed seed and Ed25519 signatures are deterministic, so recording twice gives
identical files.

| File | What it holds |
| --- | --- |
| `crypto.json` | `DiscordCrypto::verifySignature` (libsodium) on a valid signature and on every rejected variation. `dalek_signature` was signed by ed25519-dalek 2 with `SigningKey::from_bytes(&[0x0c; 32])`, so both libraries agree in both directions. |
| `inbound.json`, `inbound/*.json` | Each webhook delivery PHP handled: the exact request body (the bytes that were signed), its headers, the acknowledgement PHP returned and the event its `Chat` handlers received. |
| `render.json` | `toPlainText`, the passthrough `fromMarkdown`, and the embeds and components of `DiscordCardRenderer::render`. |
| `outbound.json` | The Bot REST requests PHP sent through `Http::fake`, the message id it read from each response, and the 429 it ignored. |

## Reading a case

- `php` is what PHP produced.
- Rust expectations for recorded PHP defects live in
  `crates/channels/tests/fixtures/discord/expected_fix.json`. Overrides
  are keyed by case name. Objects merge key by key and other values replace
  the corresponding recorded value.
- `dispatched` is keyed by the Chatogrator handler that fired. An absent key
  means PHP dispatched nothing.
- A recorded request without a `body` carries no body on the wire. Laravel
  writes "no parameters" as an empty JSON array, which the recorder drops.

## Recorded defects and the fixed behavior

| Case | PHP | Rust |
| --- | --- | --- |
| `stale_timestamp` | Accepts a correctly signed request however old its timestamp is | Rejects outside a five-minute replay window |
| `modal_submit` | Always defers with a message update | Defers a channel message when there is no underlying message to update |
| `nested_command` | `text` is `/oc`: nested subcommand names and values are lost | `/oc agent run Iris` |
| `reaction_add_custom` | Keeps only the emoji name, which cannot address the reaction | `party:7200000000000000001` |
| `message_create_webhook` | Reports a webhook author as a regular user | `isBot: true` |
| `post_unescaped_text` | Sends text unescaped and wraps `@handle` in mention brackets, so `@everyone` in echoed user text pings the server | Escapes display text and sends `allowed_mentions: { "parse": [] }` |
| `post_to_thread` | Posts to the parent channel of a thread | Posts to the thread |
| `edit_markdown` | Keeps link previews on edits | Suppresses them, as sends do by default |
| `rate_limit` | Parses a 429 body like a success | `Error::RateLimited` with the 1.25 s delay and the bucket state |

Every text send, edit and caption carries `allowed_mentions` with an empty
parse list; PHP never set it. The `mention` case under `markdown` in
`render.json` is the PHP output that the escaping replaces.

## Not recorded

- Card image URLs: the neutral card has no image.
- Button colors: the neutral card has no style, so callback buttons are
  secondary in Rust while the fixture only uses PHP's default style.
- Autocomplete choices, history, pins and thread listing, which have no
  neutral operation.

## Regenerating

The PHP recording instructions here apply to the [pre-cutover revision](https://github.com/OpenCompanyApp/opencompany/blob/3575b2ee0bbcf6a053485eb453b3512977b1e7b6/README.md).

`RECORD_DISCORD_CONFORMANCE=1 vendor/bin/phpunit tests/Feature/Conformance/DiscordWireTest.php`

The recorder stops at the wire boundary, before PHP receipt writes, agent
dispatch, policy decisions, notification routing and VFS capture.
