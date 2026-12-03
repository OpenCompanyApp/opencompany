# OpenCompany memory core

`memory-core` is the framework-free port of the pure logic in
`app/Services/Memory`: token estimates, chunking, context windows and budgets,
retry pruning and deduplication, output truncation, prompt frames, memory
scope, conversation compaction, memory flush, hybrid search scoring and
reranking. It performs no I/O, reads no clock and holds no model ids; the
application supplies database rows, catalog data, model answers and storage.

- Start from the crate docs (`cargo doc -p memory-core --open`). Every module
  states which PHP service it ports and what the application must pass in.
- [`php`] is public on purpose: the conformance vectors pin the PHP built-ins
  the services depend on, and other ports of PHP code need the same results.
- The shared vectors in [`tests/conformance/memory`](../../../tests/conformance/memory/README.md)
  are recorded by the PHP services and run unchanged in
  `tests/conformance.rs`. Floats are compared with a `1e-12` tolerance;
  everything else is exact.

## Agent runtime integration

Pass the runtime's ordered, authorized sections to
`prompt_frame::split_sections`. Use `PromptFrame::system_prompts` for the
provider request and `full_prompt` when estimating the system reserve. Call
`budget::snapshot_for_window` with that prompt and the resolved catalog window.
Use `budget::snapshot` when the caller has the catalog and admin overrides but
still needs to resolve the window.

Differences from the PHP services, all deliberate:

- Zero and negative overlap start the next chunk at the new paragraph.
  The fixtures retain the original PHP output alongside the corrected output.
- `Str::limit` is not ported. PHP caps the stored compaction error at 4000
  display columns; the application applies that when it persists the record.
- Provider and model ids for the summary, embedding and reranking calls are
  configuration of the application, so `CompactionConfig` and
  `RerankingConfig` do not carry them.
- `ModelContextRegistry` takes the catalog's context windows as data
  ([`context_window::ContextCatalog`]) instead of reading the AI catalog.
- Reranking takes the route (pass-through or pointwise) as an input; the
  provider names that choose it in PHP belong to the application's catalog.
- Numeric-string argument keys whose PHP comparison order is not transitive
  may sort differently from PHP when an object has more than sixteen keys.
