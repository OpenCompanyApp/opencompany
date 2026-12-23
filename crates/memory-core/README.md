# OpenCompany memory core

`memory-core` holds the framework-free logic behind agent memory: token estimates, chunking, context windows and budgets,
retry pruning and deduplication, output truncation, prompt frames, memory
scope, conversation compaction, memory flush, hybrid search scoring and
reranking. It performs no I/O, reads no clock and holds no model ids; the
application supplies database rows, catalog data, model answers and storage.

- Start from the crate docs (`cargo doc -p memory-core --open`). Every module
  states what the application must pass in.
- `tests/conformance.rs` runs the shared vectors in
  [`tests/conformance/memory`](../../tests/conformance/memory/README.md), recorded
  from the earlier PHP application. Floats are compared with a `1e-12`
  tolerance; everything else is exact.
- The `php` module reproduces the PHP built-ins that those vectors depend on.

## Agent runtime integration

Pass the runtime's ordered, authorized sections to
`prompt_frame::split_sections`. Use `PromptFrame::system_prompts` for the
provider request and `full_prompt` when estimating the system reserve. Call
`budget::snapshot_for_window` with that prompt and the resolved catalog window.
Use `budget::snapshot` when the caller has the catalog and admin overrides but
still needs to resolve the window.

The application supplies what the crate does not decide:

- the provider and model ids for the summary, embedding and reranking calls
  (`CompactionConfig` and `RerankingConfig` do not carry them);
- the catalog's context windows, as `context_window::ContextCatalog`;
- the reranking route, pass-through or pointwise;
- the length limit on a stored compaction error.

Zero and negative overlap start the next chunk at the new paragraph. The
fixtures keep the original recording next to the corrected output.
