# MCP conformance vectors

The Laravel MCP adapters run these inputs in
[the PHP conformance test](https://github.com/OpenCompanyApp/opencompany/blob/3575b2ee0bbcf6a053485eb453b3512977b1e7b6/tests/Feature/Conformance/McpConformanceTest.php). They cover the
three adapters that are pure functions of their input: schema translation, tool-result
normalisation and configuration import. The network client, pinning and OAuth have no
PHP counterpart to record from and are covered by the Rust integration tests in
`crates/mcp/tests`.

## Running and recording

The PHP recording instructions here apply to the [pre-cutover revision](https://github.com/OpenCompanyApp/opencompany/blob/3575b2ee0bbcf6a053485eb453b3512977b1e7b6/README.md).

- Verify with `vendor/bin/phpunit tests/Feature/Conformance/McpConformanceTest.php`.
- To record an intentional behavior change, set `RECORD_MCP=1` for the same command and
  review the resulting JSON diff. Verification is the default.

The PHP test owns the inputs. The Rust crate runs the committed JSON files unchanged from
`crates/mcp/tests/conformance.rs`. No fixture contains a secret, a timestamp or a
random value.

## How to compare

PHP arrays serialize an empty map as `[]`, and PHP cannot tell a map from a list at all.
The Rust side therefore compares JSON structurally, with one allowance: an empty array
and an empty object are equal. Every other value must match exactly, arrays in order.

Object key order is not part of the contract, with one exception that follows from it:
the `required` list of a translated object schema lists names in the order the server's
`properties` were written, because PHP filtered the property map in that order.

## Files

### `schema-translation.json` (format `opencompany.mcp-schema/v1`)

`McpSchemaTranslator::translate` wrapped in the framework's object schema, which is what
the agent runtime handed to the model. Each case is an `inputSchema` and the `schema`
produced from it. Rules the vectors pin:

- One `type` per property: `string` (also for a missing or unknown type, and for a type
  list), `integer`, `number`, `boolean`, `array`, `object`.
- `enum` only on strings, kept in the server's order.
- `items` on every array; a string when the server gave none.
- Nested objects keep their own `properties` and `required`.
- The names of required properties are hoisted into the object's `required` list, in
  property order; an object with no properties has neither member.
- `description` is kept, an empty one included. Every other member (`title`, `default`,
  constraints) is dropped.

Cases named `throws in PHP: …` record inputs where PHP threw a `TypeError`. The Rust
translator treats the offending member as absent instead of failing; the Rust test states
the exact result for each.

### `parameters.json` (format `opencompany.mcp-parameters/v1`)

The flat parameter map of `McpProxyTool::parameters()`, which the external-tool registry
used: top-level properties only, `required` as a flag, `type` copied as written (a type
list stays a list), and `description` and `enum` kept only when not false-y under PHP's
`empty()` — which drops `"0"`, `0`, `false` and `""`, and keeps a string `enum`.

### `result-normalization.json` (format `opencompany.mcp-result/v1`)

`McpResultNormalizer::normalize` for a `tools/call` result: `success` is false exactly
when `isError` is true; `text` joins the text blocks with newlines or is
`No response content`; `raw` is the whole result. The Rust client's typed model keeps
`raw`, so the Rust test compares both sides after passing them through that model.

Not recorded, and different on purpose in Rust:

- A result whose only text is `"0"`: PHP's `?:` reported `No response content`; Rust
  keeps the text.
- A content block with an unknown `type`, or a text block without a `text` string: PHP
  skipped the block; Rust refuses the whole result with a protocol error instead of
  dropping part of the answer.
- A non-string `description`: PHP coerced a scalar and threw on an array; Rust treats
  it as absent.

### `config-import.json` (format `opencompany.mcp-config/v1`)

`McpConfigImporter::normalizeServers`: the server list under `mcpServers` (or `servers`
when `mcpServers` is absent or `null`), each entry with its key as `name`. An entry's
own `name` wins over its key. A list is read the way PHP read any array: an entry of a
list is named by its position, and a document or list that is empty is empty whatever
its JSON shape. Cases with `"error": true` made PHP throw a `TypeError` and make Rust
return a typed configuration error.
