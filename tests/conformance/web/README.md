# Web search and fetch conformance

Recorded from the web search and fetch code of the earlier PHP application, with scripted
HTTP and DNS and synthetic credentials. [How recordings are kept](../README.md#recorded-fixtures).

Run `cargo test -p web --locked` from the repository root, and again with
`--features serde_json/arbitrary_precision`, which the application enables.

- `providers.json` captures the outgoing method, URL, headers and body as well as normalized results and provider errors.
- `managers.json` and `tools.json` cover fallback, cache and usage behavior, argument coercion and output formatting.
- `cache.json`, `credentials.json` and `policy.json` pin cache identity, credential lookup order and domain restrictions.
- `compat.json`, `entities.json` and `extraction.json` capture PHP string, JSON and extraction behavior.

The crate checks workspace policy again on cached fetch final URLs and on every direct redirect. It treats DNS names with a trailing root label as equivalent. The network policy is supplied by `crates/net`, whose direct client filters mixed DNS answers at connection time. External readers require public-only answers before receiving the target URL. Endpoints that change origin cannot inherit a deployment API key.

Usage records omit `raw` provider payloads. HTML responses respect the tool's chunk size. Invalid compressed bodies return a stable provider error.

The HTML5 parser reparents the invalid table inside a paragraph in the `tables` vector. The PHP tool fixture uses an unpersisted agent, so Rust verifies the emitted audit scope separately and uses the manager fixtures to verify persisted event fields.
