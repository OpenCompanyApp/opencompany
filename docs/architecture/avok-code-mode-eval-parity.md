# Avok Code Mode eval parity

The six prompts and expected outcomes come from `tests/Evals/CodeModeGlmEvalTest.php`. The Avok eval reports the outcome and whether the model completed a `code_exec` call separately, as the PHP eval does. Five authored Ruby scripts exercise the previously failing cases through the Avok registry and the real guest without a model.

## Catalog comparison

The PHP `CodeApiDocGenerator` produced 10,664 bytes for Tables, 7,731 for Docs and 11,294 for Lists for an agent with the fixture capabilities. The Avok baseline exposed none of those three namespace pages. Its VFS page was 12,618 bytes against PHP's 10,989, with the first differing byte in the heading at offset 2.

The seven recorded PHP function pages and schemas live in `tests/conformance/code-mode/php-eval-capabilities.json`. The Rust doc regression compares the generated function pages byte for byte with those recordings. Row updates document Avok's requirement for a separate, authorized schema edit before writing an unknown column. Namespace pages include the capabilities available in the Avok registry. The shared PHP examples show the structured Tables offset and 100-row page cap. The VFS guide explains Avok's opaque cursors and atomic publication.

## Baseline trace and changes

The initial 1/6 Avok eval and a traced reproduction both counted a completed `code_exec` call as part of passing. PHP scores the answer or persisted effects. The reproduction is the source of the tool observations below.

| Case | Baseline trace | Avok change |
| --- | --- | --- |
| Owner grouping | Direct VFS shell reached the correct totals after a rejected `sort` delimiter. The model submitted no Ruby. | `app.tables.list` and `app.tables.get_rows` return table metadata and flat row hashes suitable for Ruby aggregation. |
| Document search | Direct VFS calls found both exact titles after trying a missing mount. The reply described the non-matches explicitly and the model submitted no Ruby. | `app.docs.search` returns the PHP keyword, semantic or mixed envelope. The eval accepts an explicitly negated non-match on the same line. |
| Follow-up creation | Direct VFS calls found the right companies. The attempted write used unquoted YAML for a title containing a colon. The turn exhausted its steps without committing the tasks. | `app.lists.projects` returns project IDs and `app.lists.create_item` takes the title directly. One publication contains all staged items. |
| Large-table paging | Direct shell calls counted 43 of 260 correctly. The model submitted no Ruby. | `app.tables.get_rows` returns flat rows via `limit` and `offset`; the fixed script reads all 260 across three pages. |
| Row update | A direct VFS patch updated only the target row and the model verified it. The model submitted no Ruby. | `app.tables.search_rows` finds the row ID and `app.tables.update_row` stages the edit. The fixed script reads the staged status before publication and checks the committed result. |

The aggregation case did use Ruby in the baseline. Its attempted `cursor: nil` failed argument validation and `require 'json'` failed sandbox validation. The successful retry omitted the first cursor and used the guest's built-in JSON module. The bridge now treats a nil value for an optional non-nullable parameter as omitted for PHP-compatible capabilities. The VFS read byte allowance in Code Mode follows the callback cap independently of the model token budget. The sandbox still caps a run at 50 callbacks, 64 KiB of console output and 2 MiB per callback reply. An expected domain rejection raises inside Ruby, records the callback failure and prevents publication of the staged set.

## Live GLM rerun

The six PHP prompts passed once each on Avok using the coding-plan endpoint. The Avok fixture supplies an approved Docs folder and a named follow-up project. The system prompt directs the agent to read the relevant Code Mode reference. The PHP column records the reference run's outcomes.

| Case | PHP outcome | Avok outcome | Avok executed Ruby |
| --- | --- | --- | --- |
| Deal aggregation | Pass | Pass | Yes |
| Owner grouping | Pass | Pass | Yes |
| Document search | Pass | Pass | No |
| Follow-up creation | Pass | Pass | Yes |
| Large-table paging | Pass | Pass | Yes |
| Row update | Pass | Pass | No |

Avok scored **6/6**, matching PHP's **6/6**. GLM used direct VFS tools for document search and row update, and the fixed Ruby scripts passed both cases.
