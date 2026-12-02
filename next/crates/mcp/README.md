# OpenCompany MCP client

`mcp` is the rebuilt MCP client on the official [`rmcp`](https://docs.rs/rmcp) crate:
Streamable HTTP, pinned tool definitions, OAuth 2.1, and every byte on the wire through
the SSRF-safe `net::SafeClient`. See the [rewrite plan](../../../docs/planning/laravel-rust-rewrite.md#mcp)
and [Connections, events and routines](../../../docs/planning/connections-events-routines.md#1-connections)
for what it replaces and why.

- Build one [`Client`] from the application's `SafeClient` and call `connect` per
  request or job; a `Connection` is one session and nothing is registered globally.
- `list_tools` returns hashed `ToolDefinition`s. Keep the approved hashes in a
  `PinnedSet`, compare each listing with `diff`, and call only what the diff reports
  as unchanged. Approvals are the application's; this crate never makes one.
- `translate` and `parameters` narrow a tool's input schema to the JSON Schema the
  agent runtime uses; `result::normalize` reduces a result to success, text and raw
  data. All three match the vectors recorded from PHP in
  `tests/conformance/mcp`.
- OAuth: implement `TokenStore` and `AuthorizationStateStore` on the vault, give the
  flow to the client with `with_oauth`, and drive it from the errors a connection
  returns: `AuthorizationRequired` carries the challenge to start with,
  `complete` finishes the callback, `upgrade_scope` starts a step-up.

Rules the crate keeps, so the application does not have to:

- Never build an HTTP client of its own; the only `reqwest::Client` is the one inside
  the `SafeClient`, and the endpoint is checked against the network policy before the
  transport exists.
- Never follow a redirect for an MCP request; for OAuth, only within one origin and
  never with a body on a 301, 302 or 303.
- `Error` never carries a URL, header, token or response body. Endpoint URLs can hold
  bearer tokens in their query, so they are treated as secrets everywhere, including
  `Debug`.
- Server text (descriptions, instructions, results, error messages) is untrusted
  input: hashed, passed through and exposed as data, never interpreted.

[`Client`]: src/client.rs
