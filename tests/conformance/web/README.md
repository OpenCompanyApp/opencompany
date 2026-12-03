# Web search and fetch conformance

The PHP recording instructions here apply to the [pre-cutover revision](https://github.com/OpenCompanyApp/opencompany/blob/3575b2ee0bbcf6a053485eb453b3512977b1e7b6/README.md).

Run `vendor/bin/pest tests/Feature/Conformance/WebConformanceTest.php` to verify the PHP recordings. Set `RECORD_WEB=1` for that command to refresh them. The recorder uses scripted HTTP and DNS, and the credentials in the fixtures are synthetic.

Run `cargo test -p web --locked` from the repository root to verify the Rust port. The same test suite runs with `--features serde_json/arbitrary_precision`, which is enabled in the application dependency graph.

- `providers.json` captures the outgoing method, URL, headers and body as well as normalized results and provider errors.
- `managers.json` and `tools.json` cover fallback, cache and usage behavior, argument coercion and output formatting.
- `cache.json`, `credentials.json` and `policy.json` pin cache identity, credential lookup order and domain restrictions.
- `compat.json`, `entities.json` and `extraction.json` capture PHP string, JSON and extraction behavior.

The Rust port checks workspace policy again on cached fetch final URLs and on every direct redirect. It treats DNS names with a trailing root label as equivalent. The network policy is supplied by `crates/net`, whose direct client filters mixed DNS answers at connection time. External readers require public-only answers before receiving the target URL. Endpoints that change origin cannot inherit a deployment API key.

Usage records omit `raw` provider payloads. HTML responses respect the tool's chunk size. Invalid compressed bodies return a stable provider error.

The HTML5 parser reparents the invalid table inside a paragraph in the `tables` vector. The PHP tool fixture uses an unpersisted agent, so Rust verifies the emitted audit scope separately and uses the manager fixtures to verify persisted event fields.
