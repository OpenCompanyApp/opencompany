# Slack wire conformance

The vectors record the locked Chatogrator adapter through its webhook,
renderer and Web API entry points. The recorder uses fixture credentials,
a frozen signing clock and `Http::fake` responses.

- `inbound.json` contains signed JSON and form payloads, response status
  and challenge bodies, and fields passed to PHP handlers.
- `render.json` contains Slack text and card conversions.
- `outbound.json` captures the HTTP method, destination, authentication
  presence, body and observed result for each operation.

The Rust tests check corresponding fields in the shared channel envelopes
and the actual Web API requests over loopback. `expected_fix` documents
corrections to the recorded behavior. The Rust envelopes also retain
provider-specific payloads and represent thread roots separately from the
message timestamps targeted by edits, deletions and reactions.

Verify the PHP snapshots from the repository root with:

The PHP recording instructions here apply to the [pre-cutover revision](https://github.com/OpenCompanyApp/opencompany/blob/3575b2ee0bbcf6a053485eb453b3512977b1e7b6/README.md).

```sh
vendor/bin/phpunit tests/Feature/Conformance/SlackWireTest.php
```

Regenerate explicitly with:

```sh
RECORD_SLACK_CONFORMANCE=1 vendor/bin/phpunit tests/Feature/Conformance/SlackWireTest.php
```

From the repository root, run the Rust tests with:

```sh
cargo test -p opencompany-channels --locked
cargo test -p opencompany-channels --locked --features serde_json/arbitrary_precision
```
