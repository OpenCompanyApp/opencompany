# Memory conformance vectors

Language-neutral test cases for the pure logic of OpenCompany's memory
services (`app/Services/Memory`). The PHP services produce them in
`tests/Feature/Conformance/MemoryConformanceTest.php`. The Rust port
(`crates/memory-core`) runs the same files unchanged.

## Running and recording

The PHP recording instructions here apply to the [pre-cutover revision](https://github.com/OpenCompanyApp/opencompany/blob/3575b2ee0bbcf6a053485eb453b3512977b1e7b6/README.md).

- Verify with `vendor/bin/phpunit tests/Feature/Conformance/MemoryConformanceTest.php`.
- To record an intentional behaviour change, set `RECORD_MEMORY=1` for the
  same command and review the JSON diff. Verification is the default.

The recordings do not depend on local configuration: every `memory.*` setting
is pinned to the committed defaults of `config/memory.php`, the clock is frozen
at `2026-01-02T03:04:05+00:00`, `Str::random()` returns `rrrrrrrrrrrr`, and the
only model call (the compaction summary) is faked. PHP 8.4 and PHP 8.5 produce
byte-identical files.

## Files

| File | Format | Covers |
|---|---|---|
| `tokens.json` | `opencompany.memory.tokens/v1` | `TokenEstimator::estimate` with the PHP word and character counts it uses |
| `php-semantics.json` | `opencompany.memory.php-semantics/v1` | PHP built-ins the services depend on: `round`, `levenshtein`, float formatting, `json_encode` flags, `ksort` |
| `chunking.json` | `opencompany.memory.chunking/v1` | `ChunkingService::chunk` |
| `context-windows.json` | `opencompany.memory.context-windows/v1` | `ModelContextRegistry::getContextWindow` |
| `budget.json` | `opencompany.memory.budget/v1` | `ContextBudget::snapshot` |
| `pruning.json` | `opencompany.memory.pruning/v1` | `ContextPruner::prune` |
| `deduplication.json` | `opencompany.memory.deduplication/v1` | `ToolResultDeduplicator::deduplicate` |
| `truncation.json` | `opencompany.memory.truncation/v1` | `OutputTruncator::truncate` |
| `compaction.json` | `opencompany.memory.compaction/v1` | `ConversationCompactionService` plans, runs and decisions, durable memory extraction, and the `MemoryFlushService` decision and prompt |
| `prompt-frame.json` | `opencompany.memory.prompt-frame/v1` | `PromptFrameBuilder::splitSections` and the system prompts the agent sends |
| `scope.json` | `opencompany.memory.scope/v1` | `MemoryScopeGuard` |
| `search.json` | `opencompany.memory.search/v1` | `DocumentIndexingService` rank fusion, score normalisation and `tsquery` building |
| `rerank.json` | `opencompany.memory.rerank/v1` | `RerankingService` pointwise reranking and its degradation to hybrid order |

## Common conventions

- Each file has a `format`, a `description` and one list of cases per behaviour
  (`cases`, `plans`, `runs`, `decisions`, ...). Every case has a `name`.
- A case `config` holds the `config/memory.php` sections it overrides, in the
  PHP key names. Missing fields take the committed defaults, as a deep merge
  into `config/memory.php` would: an implementation deserializes the section
  with defaults for absent fields.
- Model ids, providers and aliases are invented for the vectors; no real
  model id appears in them.
- Floats are compared with an absolute tolerance of `1e-12`. Everything else
  must match exactly. PHP and Rust compute the scores with the same IEEE 754
  operations, so in practice the floats match exactly as well.
- Messages in transcripts use the wire shape of the Rust types:
  `{"tool_results": [{"id", "name", "arguments", "result", "result_id"}]}`
  for tool result messages and `{"other": ...}` for any other message.
  `arguments` is a JSON object whose key order is kept and an empty object
  travels as `[]`, as PHP encodes an empty array; `result` is a string or the
  decoded JSON of any other value.

## Notes per file

- **tokens**: `words` and `chars` are the intermediate PHP values
  (`str_word_count`, `mb_strlen`). A word is a run of ASCII letters,
  apostrophes and hyphens, with PHP's first and last character exceptions.
- **chunking**: `documents` is a shared map of documents; each case names one
  and lists the resulting chunks in full. The `expected_fix` cases record
  PHP's output in `expect` and the corrected Rust output in `expected_fix`.
  Zero and negative overlap both start the new chunk at the new paragraph.
  The indexing cases also pin the zero-based index and SHA-256 content hash.
- **context-windows**: `overrides` is the admin setting
  `model_context_windows` in stored order; keys are model ids or
  `provider:model`. `provider` may be null. The catalog is synthetic.
- **compaction**: `runs` record the real `compact()` over database rows with
  the summary model faked. `existing` is the stored summary row before the run
  (`circuit_minutes` is relative to `now`, `agent_id` only when the row belongs
  to another agent); `response` is the faked model answer or `"throws"`.
  `expect.record` is the row after the run and `expect.prompt` the prompt sent.
- **rerank**: `answers` holds one judge answer per document (`null` is a failed
  call); `probe` is whether the reranker was reachable; `expect.requests` are
  the HTTP requests the PHP service made.
