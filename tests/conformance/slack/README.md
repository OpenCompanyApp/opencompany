# Slack wire conformance

Recorded from the Slack adapter of the earlier PHP application, through its
webhook, renderer and Web API entry points, with fixture credentials and a frozen
signing clock. [How recordings are kept](../README.md#recorded-fixtures).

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

From the repository root, run the Rust tests with:

```sh
cargo test -p opencompany-channels --locked
cargo test -p opencompany-channels --locked --features serde_json/arbitrary_precision
```
