# VFS shell conformance vectors

The Laravel VFS executor runs these commands against fresh in-memory storage in
[the PHP conformance test](https://github.com/OpenCompanyApp/opencompany/blob/3575b2ee0bbcf6a053485eb453b3512977b1e7b6/tests/Feature/Conformance/VfsShellConformanceTest.php).
The vectors cover the shell and its facade calls. The VFS feature suite also
exercises database-backed mounts and real policy decisions.

## Running and recording

The PHP recording instructions here apply to the [pre-cutover revision](https://github.com/OpenCompanyApp/opencompany/blob/3575b2ee0bbcf6a053485eb453b3512977b1e7b6/README.md).

- Verify with `vendor/bin/phpunit tests/Feature/Conformance/VfsShellConformanceTest.php`.
- To record an intentional behavior change, set `RECORD_VFS_SHELL=1` for the
  same command and review the resulting JSON diff. Verification is the default.

The PHP test owns the command inputs. Other implementations should run the
committed JSON files and compare the results they produce.

## Rust conformance ratchet

From the repository root, run `cargo test --locked -p vfs-shell --test execution
shell_conformance_ratchet -- --nocapture` to see the pass and failure counts
for each command family. The runner executes every shell vector against a fresh
in-memory filesystem and compares the recorded result, trace and effect, plus
syntax where present. It validates continuation payloads by running `cursor_from`
when specified.

`pending.txt` must stay empty. Every mismatch fails the test, including a
mismatch against a deliberate fix recorded in `expected_fix`.

## Shell files

Each command-family file has format `opencompany.vfs-shell/v1`.

- **Inputs** — Start each case with an empty root directory and the file's
  fixture map, `fixture_fs`. Apply the optional case-level map by replacing
  whole entries. A null value is a directory, a string is UTF-8 bytes and
  `{"base64":"…"}` is binary content. List immediate children in byte order.
  Directories expose `browse` and `read`. Files expose `read` and `write`,
  byte size, the fixture's fixed modification time
  (`2026-01-02T03:04:05+00:00`), MIME type by extension and lowercase hexadecimal
  SHA-256 version. Every node's canonical path is its input path. Context
  supplies the actor and workspace IDs, test clock and temporary-name character.
- **Options and policy** — `budget` optionally overrides the named VFS
  budget fields. `policy` defaults to `allow`. `deny` returns a permission
  error at the write gate. `approval` returns a pending approval with the
  fixture ID `approval-1`. Mutations are visible to later commands in the same case.
- **Results** — Compare stdout and stderr byte for byte, including trailing
  newlines and escaped NULs. Success has the executor's flat result envelope,
  including the exit code and `final_cwd`. `cwd` always holds the starting directory. A domain error includes `error.code`, `error.message`
  and `error.context`. If an exception has no stderr, the recorder uses its
  message. If it has no exit code, the recorder uses `2`, or `null` for a
  pending approval. `effect` is the independent replay classification,
  `read` or `write`.
- **Syntax** — The `shell` family includes the lexer's parsed pipeline groups
  as `syntax`, or a `syntax_error`. Syntax contains the quote and glob masks,
  redirections in source order, static stdin, the status-negation flag and
  the source span.
- **Events** — An ordered trace of explicit shell authorization checks and
  successful fixture writes, patches, moves, copies, deletions and truncations.
  Binary write data is base64. ZIP and tar writer events record the archive type
  because the writers embed wall-clock timestamps. The cases verify archive
  creation by reading the result back through the real listing or extraction
  command.

### Paging

The runtime encrypts and authenticates a JSON payload with `version`, `path`,
`adapter`, `scope`, `state` and `seen`. The recorder stores the decrypted object
in `next_cursor` (including under error context) and substitutes its compact
JSON form for quoted ciphertext after `pass cursor` in stdout and stderr. It
preserves the rest of the text. Scope is lowercase hexadecimal SHA-256 of
`workspace_id + "|" + agent_id`. These fixtures contain no ciphertext or
installation key. The Rust fixture uses compact JSON as its test token so it
can exercise payload binding without reproducing PHP's encryption envelope.

A `cursor_from` command runs with the case's starting directory and budget, and
its actual token is passed to the case command. The vector records the
corresponding payload as its `cursor` input. A string-valued `cursor` is an
intentionally malformed opaque token. Fixture directories use
`compatibility-offset-v1`. The generated file `/files/paged.ndjson` uses
`fixture-ndjson-v1` and returns up to `maxEntries` complete records per page.
Both use `{"offset":N}` as continuation state. `find` issues its own cursor
from the actual shell executor. The runtime must still authenticate and bind
tokens before treating their payloads as input.

## Reference file

`reference.json` has format `opencompany.vfs-reference/v1`. It records the
shell command catalog, VFS operation descriptions and input schemas, guide
text, Code Mode catalog and OpenAPI reference from their PHP generators.

## Intentional fixes

An optional `expected_fix` entry documents a deliberate divergence from
the PHP baseline. Its `reason` is a short explanation and `expected` is an
object replacing named result fields. It replaces whole values, so a change
to `result` or `events` supplies the complete replacement. The PHP
recorder preserves this annotation and verifies the original output. Rust
compares against the annotated expectation when present and the PHP baseline
otherwise. See the short display-read case for a truncated marker that PHP
records without setting the truncation flag.
