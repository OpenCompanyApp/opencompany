# Agents without a computer

Status: accepted, partly built. [The VFS and Code Mode](../architecture/vfs.md) describes what works today. This
page records the decisions and what comes next.

## Goal

An agent without a computer can do almost all office work through the governed VFS and Code Mode. The VFS behaves
like a computer as far as we can make it do so in Rust, and every write is still a governed change set. A
computer stays optional ([pillar 2](../PRODUCT_DIRECTION.md#2-own-computer-per-agent-optional-strongly-recommended)).

## What needs a computer

| Work | Without a computer |
|---|---|
| Read PDF, Word, PowerPoint and Excel files | Yes: text projections |
| Analyse tables: joins, grouping, sums | Yes: `sql` |
| Make PDFs, spreadsheets, charts and Word files | Yes: `render` |
| Edit several files that must land together | Yes: one change set per command or script |
| Scripts with variables, loops and functions | Yes in Ruby. In the shell: planned |
| Wait, poll, retry, continue tomorrow | Planned: durable routine steps |
| Read public web pages | Planned: guarded fetch |
| Read a Git repository | Planned: read-only `/repos` |
| Sign in, MFA, CAPTCHAs, human takeover | No |
| Install software, build code, run coding-agent CLIs | No |
| Desktop apps, local devices, long-lived processes, open ports | No |
| Heavy media work, exact LibreOffice layout, committing and pushing with Git | No |

Most long-running work is waiting. Waiting belongs in a durable routine step, not on an idle computer.

## Decisions

1. **VFS plus Code Mode is the default** for agents without a computer.
2. **The shell grows to a full bash-like grammar**: variables, loops, functions, subshells, substitution.
3. **Every write goes through the governed pipeline.** Familiar commands are front ends to it and never a bypass.
4. **SQL runs on DataFusion**, in Rust and with a hard memory limit, so a self-hosted server stays one binary.
5. **Parsers of untrusted files never run in the server process.** They run in a sandboxed child process.
6. **mruby is the only scripting runtime.** Python or JavaScript would need a separate product decision.
7. **The VFS reads common binary formats itself.** Text recognition of scans goes to the model's vision or an
   optional extra service.

## Next

**The shell.** The grammar above, with limits on steps, loops and call depth. A session that remembers variables,
functions and history per agent and conversation. The parser may be `brush-parser`; the executor stays ours.

**Waiting.** Routine steps that save progress and continue after a restart, `app.sleep_until`,
`app.wait_for_event`, and `app.state`, a small key-value store per routine and per agent. A resumed step never
repeats a completed write.

**New mounts.** Each goes through the policy engine, and each that holds workspace data is part of the export.

| Mount | Content |
|---|---|
| `/issues` | Replaces `/lists` and `/tasks` when Lists become Issues |
| `/connections` | Drive, mail, calendar and other connections |
| `/artifacts` | Pages and interactive artifacts, with versions |
| `/skills` | SKILL.md skills |
| `/scratch` | Temporary space for one run, with a quota |
| `/repos` | Read-only Git for connected repositories: log, diff, blame, files |

**The web.** `fetch` and `app.web.fetch` with an allowlist per workspace. Fetched content is marked untrusted. An
optional helper service can render pages that need JavaScript. It holds no cookies or logins, and a self-hosted
server works without it.

**Familiar commands.** Agents know Unix. These become front ends to the governed pipeline:

| Command | What it does here |
|---|---|
| `git status`, `diff`, `commit -m`, `log`, `revert` | Show, submit and undo change sets. No branches or push |
| `sudo -m "why" <command>` | Asks for approval of that exact change set. It grants nothing by itself |
| `ls -l`, `whoami`, `id` | The real permissions, from the policy engine |
| `crontab`, `at`, `cmd &`, `jobs`, `wait` | Routines, one-off runs and background runs |
| `curl`, `wget` | Governed fetch. Anything that changes an external system is an external send |
| `mail`, `write` | Mail connection, direct messages and channel posts |
| `ruby -e`, `~/bin/<name>` | Code Mode as a command, and saved scripts |

**Office work.** Later commands, each metered or sandboxed as needed: `llm` for classifying and extracting in a
pipeline, `transcribe` and `describe`, templates and PDF forms, editing a spreadsheet without losing its formulas,
comparing documents, leases on items in a shared inbox, parallel batches with one approval, and small business
tools such as UBL invoices, VAT number checks and currency conversion.

**WASI experiment.** Test whether real programs compiled to WASI can run with our draft layer as their file
system, and whether that can replace hand-written commands.

## Rules that never change

- No host process runs for an agent command, except the sandboxed workers and the Ruby guest.
- Every script has limits on steps, time, output and nesting. A runaway loop ends with a clear error.
- Permissions apply before a scan. An unreadable table is never registered as a SQL source.
- Outbound requests go only through the guarded network client: private addresses are refused and redirects are
  checked again.
- Content that was extracted or fetched counts as untrusted for approvals.
- A batch approval covers exactly the listed items, and each item still passes the policy.

## Not planned

A Python or JavaScript scripting runtime, a browser with logins outside a computer, Git push without a computer,
exact Office layout, a required OCR engine, and any write path that skips the change set.

## Scenarios to test against

| Scenario | What it exercises |
|---|---|
| Monthly close | E-invoices in, VAT checks, currency conversion, bank reconciliation with `sql`, one reviewed commit |
| Lead enrichment | Read 300 websites in parallel, update the table, one batch approval for the emails |
| Support triage | Take the next message, classify it, create an issue or hand it to a person |
| Voice notes and photos from the field | Transcribe, describe, create an issue with the photo |
| The CFO's spreadsheet | Change one cell, recalculate, keep formulas and formatting, review the difference |
| Contract review | Compare versions, find clauses across many contracts, propose reminders |
| A wrong bulk edit | Dry run and review before, one revert after |
