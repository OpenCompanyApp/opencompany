# The tier without a computer: emulating a computer in the governed VFS

Status: **Accepted by the owner, 2026-12-02.** Linear: epic GIN-2797, children GIN-2798 to GIN-2828.
Part of the [Rust rewrite](laravel-rust-rewrite.md#tier-without-a-computer).

This page is the design for agents that have no computer. It records what they should be able to do,
what still needs a real computer, the decisions, the architecture, the security rules, the tests and
the order of work.

## Goal

An agent without a computer should be able to do almost all office work through the governed VFS and
mruby Code Mode.

Today the VFS handles text and records well. Company data, though, is mostly PDFs, spreadsheets,
slides and web pages. An agent on a Drive mount can list a PDF but not read it. It can't join two
tables, render a report or wait a day for a reply. So a computer feels mandatory for ordinary work,
which breaks the promise in [pillar 2](../PRODUCT_DIRECTION.md#2-own-computer-per-agent-optional-strongly-recommended):
OpenCompany must work fully without one.

The Rust rewrite is the moment to close that gap. The VFS shell is being ported anyway, so we build
the bigger shell once, in Rust, instead of porting the small one and growing it later.

The direction is simple: **the VFS emulates a computer as fully as we can in Rust, and every write is
still a governed change set.**

## What needs a computer, and what only seems to

| Work | Needs a computer? | Without a computer |
|---|---|---|
| Read PDFs, Word, PowerPoint and Excel files | No | Text projections in a sandboxed extractor (GIN-2801) |
| Analyse tables: joins, group-by, sums over 50k rows | No | `sql` and `app.sql` on DataFusion (GIN-2802) |
| Produce PDFs, spreadsheets, charts and Word files | No | `app.render.*` in the sandboxed worker (GIN-2803) |
| Scripts with variables, loops and functions | No | The full shell grammar (GIN-2799) and mruby |
| Multi-file edits that land together | No | The copy-on-write overlay, one change set per run (GIN-2800) |
| Wait, poll, retry, resume tomorrow | No | Durable routine steps and `app.state` (GIN-2804) |
| Read public web pages, including JavaScript-heavy ones | No | Guarded fetch, plus an optional stateless render sidecar (GIN-2806) |
| Read a Git repository | No | Read-only `/repos` (GIN-2805) |
| Scratch space for a pipeline | No | `/scratch` (GIN-2805) |
| Sign in, MFA, CAPTCHAs, human takeover | **Yes** | Attach a computer |
| Install arbitrary software, build code, run coding-agent CLIs | **Yes** | Attach a computer |
| Desktop and GUI apps, local devices | **Yes** | Attach a computer, or a connected host |
| Long-lived processes and open ports | **Yes** | Attach a computer |
| Heavy media work, exact LibreOffice layout | **Yes** | Attach a computer |
| Full Git work: commit, push, hooks | **Yes** | Attach a computer |

Most "long-running" work is really waiting. Waiting belongs in a durable routine step, not in an idle
VM. Heavy durable pipelines still belong to Bowerbird ([boundary](bowerbird-boundary.md)).

## Decisions

| # | Decision | Notes |
|---|---|---|
| 1 | **VFS plus mruby Code Mode is the default for agents without a computer.** | A computer stays optional and recommended ([pillar 2](../PRODUCT_DIRECTION.md#2-own-computer-per-agent-optional-strongly-recommended)) |
| 2 | **Grow the shell to a full bash-like grammar.** | Variables, loops, functions, subshells, heredocs, command substitution. Both outside reviewers advised freezing the grammar; the owner overruled that: "complicated but worth it" (GIN-2799) |
| 3 | **Every write goes through the governed pipeline.** | Through a copy-on-write overlay that commits as one change set. The emulation is never a bypass (GIN-2800) |
| 4 | **Don't port PHP's known bugs.** | Golden cases that encode an audited defect are marked `expected_fix`; Rust produces the fixed behaviour (GIN-2798) |
| 5 | **SQL runs on DataFusion, not DuckDB.** | Pure Rust, a hard `MemoryPool` cap, self-host stays one binary. DuckDB is C++ and would have to run out of process. One reviewer preferred DuckDB because models write better DuckDB SQL; we chose DataFusion anyway (GIN-2802) |
| 6 | **Parsers of untrusted files never run in the server process.** | They run in a sandboxed child process, like the mruby guest (GIN-2801, GIN-2803) |
| 7 | **mruby stays the only Code Mode scripting runtime.** | Python or JavaScript needs a separate product decision. The WASI spike does not change this (GIN-2807) |
| 8 | **The VFS now reads cheap binary formats itself.** | This reverses the "extraction outside the VFS" stance in [unified-vfs-overview.md](unified-vfs-overview.md) for PDF, Office files and images. OCR of scans still goes to the model's vision or an optional sidecar |

## Architecture

```
agent ── vfs_exec / Code Mode ──▶ crates/vfs-shell (parser, executor, budgets)
                                      │ every command is a built-in; no host exec
                                      ▼
                         copy-on-write overlay (per run)
                     reads: overlay first, then mounts (authz-filtered)
                     writes: overlay only
                                      │ end of run
                                      ▼
                     one change set ─▶ policy · approvals · audit ─▶ domain services

side workers (sandboxed child processes, no network):
  extractor  — PDF, DOCX, PPTX, XLSX, images → text, CSV, metadata
  renderer   — Typst PDF, XLSX, charts, DOCX → bytes into the overlay
in-process:
  crates/sql — DataFusion over permitted Tables and tabular files
  crates/net + crates/web — guarded fetch; optional render sidecar for JS pages
```

### Shell grammar (GIN-2799)

`crates/vfs-shell` grows from pipes and redirections to a bash-like language.

| Area | Scope |
|---|---|
| Parameters | `$VAR`, `${VAR:-x}` and the other common forms, `$?`, `$@`, positional arguments, `export`, `local` |
| Words | Quoting and word splitting that behave like bash; brace and glob expansion |
| Substitution | `$(…)`, arithmetic `$((…))` |
| Input | Heredocs and here-strings |
| Control flow | `if`, `for`, `while`, `until`, `case`, `break`, `continue` |
| Structure | Functions, subshells `( … )`, groups `{ …; }` |
| Status | Truthful exit codes, `set -e`, `set -o pipefail`, newlines as separators |
| Tests | `test`, `[ ]`, `[[ ]]` built-ins |
| Redirection | To and from VFS files, including `2>file` |

- The parser may be `brush-parser`, a bash-compatible parser in Rust. The executor stays ours,
  because commands, budgets and governance are ours.
- Every command is a built-in over the VFS. `bash`, `python` and `node` keep their refusal, with a
  suggestion of what to use instead. `curl` is no longer refused: it becomes a front end to governed
  fetch (see [Agent ergonomics](#agent-ergonomics-feels-like-a-computer)).
- The tool guide and catalog text teach models the new grammar.

### Overlay and change-set commit (GIN-2800)

A real shell expects writes to take effect at once. Governance needs intent and approvals. The overlay
gives both.

- Every shell command or script, and every Code Mode run, writes into a copy-on-write overlay. Later
  reads in the same run see the overlay (read-your-writes).
- At the end of the run the overlay becomes **one change set**. Policy, approvals and audit apply once
  to the whole set: reversible changes auto-apply, delete goes to the 30-day trash, and the rest follows
  the preset table ([pillar 5](../PRODUCT_DIRECTION.md#5-company-governance-is-the-moat-one-engine-three-presets-gated-by-reversibility)).
- One approval covers the whole change set. This ends the ping-pong between two approval-gated
  permissions (audit P0 #2).
- Base versions are recorded for every touched object. A conflict returns a `conflict` error with a
  diff and never overwrites silently.
- After approval the change set applies atomically, and "revert this run" reverts all of it.
- A denial partway through a run discards the overlay; nothing half-lands.
- The same overlay backs `oc vfs` pull and push from computers, future mounts and the WASI spike.

### Extractor and renderer worker (GIN-2801, GIN-2803)

One sandboxed worker, `crates/doc-worker`, started as a child process like the mruby guest (or the
main binary re-executing itself in a worker mode). It has two jobs.

**Extract (text projections):**

- `cat report.pdf` returns extracted text. `/files/x.xlsx/` exposes each sheet as CSV. `rg` and
  `search` index the extracted text.
- Crates: `calamine` for XLSX, a PDF text crate or pdfium, a DOCX and PPTX XML reader, `image` for
  metadata and thumbnails.
- Scanned images and PDFs: OCR through the model's vision, under the workspace's AI budget. A local
  OCR sidecar is optional.
- Extractions are cached by content hash.
- A projection is derived. It is read with the same permissions as the original file and is never
  written back over it.

**Render (finished files):**

| Call | Engine | Output |
|---|---|---|
| `app.render.pdf` | Typst, with the template and data the agent supplies | PDF (also used for Docs export) |
| `app.render.xlsx` | `rust_xlsxwriter`, from rows or a SQL result | XLSX |
| `app.render.chart` | `resvg` | SVG, PNG |
| `app.render.docx` | A basic writer | DOCX |

- Matching VFS commands, such as `render pdf report.typ > /files/report.pdf`.
- Output lands in the overlay, so it reaches `/files` through the governed write path.
- Typst has no network and no file access beyond its inputs. Fonts are bundled, the same on self-host
  and Cloud.

### SQL on DataFusion (GIN-2802)

- A VFS command, `sql "select …"`, and a Code Mode call, `app.sql(…)`.
- Read-only. It queries the Tables the agent may read, plus CSV, XLSX, JSON and Parquet files under
  `/files`.
- **Permissions apply before any scan.** Only data the agent may read is ever registered as a table.
- Results go to stdout as a table, CSV or JSON. With an explicit flag, a result can be written into a
  Table through a change set.
- Each query has a hard memory pool, a time limit and a row limit. No external access and no file
  paths outside the VFS.
- It lives in a framework-free `crates/sql`, in process. DataFusion parses no untrusted binary
  formats beyond the tabular files it reads; XLSX goes through the extractor first.

### Durable routine steps and `app.state` (GIN-2804)

- Routine steps checkpoint and resume after a restart.
- `app.sleep_until`, and `app.wait_for_event` for the event log, webhooks and approvals.
- `app.state`: a small key-value store per routine and per agent, for cursors and last-seen IDs. It is
  part of `.ocarchive` exports ([data sovereignty](data-sovereignty.md)).
- A `job` Code Mode profile with a longer wall time and more callbacks than `agent` (32 MB, 45 s, 50
  callbacks in `config/code.php`). It runs only inside durable routine steps, and every step still has
  a budget.
- Pagination helpers such as `app.each_page`, so scripts stay within their callback limits.
- Steps are idempotent or carry a receipt. A resumed step never repeats a completed write.
- Compute is metered against the workspace budget.

### New mounts (GIN-2805)

| Mount | What |
|---|---|
| `/issues` | Replaces `/lists` and `/tasks`, following the move from Lists to Issues |
| `/connections` | Connector mounts such as Drive, mail and calendar, under their own policy |
| `/artifacts` | Pages and interactive artifacts, with versions |
| `/skills` | SKILL.md skills |
| `/scratch` | Per-run scratch space with a quota, cleared at the end of the run |
| `/repos` | Read-only Git through `gix` for connected Git providers: clone, log, diff, blame, file reads. No push, no hooks |

Every mount goes through the authorization engine and the on-behalf-of intersection, and every mount
that holds workspace data is covered by `.ocarchive` export.

### Web fetch and the render sidecar (GIN-2806)

- `fetch <url>` in the VFS and `app.web.fetch` in Code Mode, on `crates/net` (the SSRF-safe client)
  with readability extraction from `crates/web`.
- A per-workspace egress allowlist in policy.
- An **optional** render sidecar: a pooled headless Chromium for JavaScript-heavy public pages. URL
  in; DOM, markdown, a screenshot or a PDF out.
- The sidecar is stateless: no cookies, no logins, no persistent profile. Anything that needs a
  session stays on the agent's computer.
- Self-host works without the sidecar and degrades cleanly to plain fetch.
- Fetched content is untrusted and marked so in tool output.

### WASI spike (GIN-2807)

The next step toward emulating a computer: run real programs compiled to WASI (coreutils, busybox,
sqlite, image tools) inside `wasmtime`, with our overlay as their filesystem instead of the host disk.

The spike answers:

- Can we implement the `wasi:filesystem` host interface ourselves, backed by the overlay? What do
  performance and start-up cost?
- How do fuel, epoch interruption and `StoreLimits` map to our budgets?
- Which tools are worth shipping?
- Can it replace hand-written engines (`awk`, `sed`, `jq`) over time, given the golden cases?
- Can it share one runtime with the mruby-on-`wasmtime` spike in the [rewrite plan](laravel-rust-rewrite.md#mruby)?

Out of scope: Python or JavaScript on WASI as an agent scripting runtime. That would be a second Code
Mode runtime and needs its own product decision.

## Agent ergonomics: feels like a computer

Agents know Linux, git and Unix tools. The more the VFS looks and behaves like a normal system, the
fewer calls an agent needs to find its way, and the less often it guesses wrong. The owner approved an
ergonomics layer on top of the architecture above (GIN-2808 to GIN-2816): a VFS that **feels like a
computer to the agent, without being one.**

**The rule that holds it together:** every familiar command or file below is a front end to the same
governed pipeline, never a bypass. Scoping, policy, approvals, the on-behalf-of intersection and audit
apply exactly as for the underlying tool. The hard-deny floor still applies, and an agent never
approves.

| Familiar thing | OpenCompany equivalent | Ticket |
|---|---|---|
| A shell that remembers `cd`, variables, aliases, functions, `history` | A persistent session per agent and conversation; per agent, never shared, expires; recorded in run history | GIN-2808 |
| `/home/<agent>`, `~`, `~/.profile` | Today's `/me`; `~/.profile` loads when a session starts | GIN-2808 |
| `/tmp` | Per-run scratch (`/scratch`, GIN-2805) | GIN-2808 |
| `/etc` | Read-only workspace configuration: members, Spaces, effective policy | GIN-2808 |
| `/var/log` | Tails of the event log and audit log the agent may read | GIN-2808 |
| `/proc/self` | The current run, remaining budget, pending approvals, active grants | GIN-2808 |
| `/mnt/<connection>`, `/dev/null` | Connection mounts; a discard sink | GIN-2808 |
| Login banner, `man`, `help`, `README` | A short orientation message like Home ("3 approvals pending, 2 mentions, routine X failed"); help generated from the command registry and mount metadata | GIN-2808 |
| `git status`, `diff`, `add`, `restore` | Pending changes in the overlay, shown as a unified diff (rows and issue fields as text); stage or drop single changes | GIN-2809 |
| `git commit -m "<reason>"` | Creates the change set with that reason; output says auto-applied, needs approval (with a link) or denied | GIN-2809 |
| `git log`, `blame`, `show`, `revert` | Change-set history with human and agent authors; per-line authorship; revert through the same pipeline | GIN-2809 |
| `/bin/<tool>` | Every granted built-in tool, MCP tool and connection action; flags and `--help` from its JSON schema; output as JSON lines or a table | GIN-2810 |
| `~/bin/<name>` with `#!/usr/bin/env ruby` | Saved mruby scripts, run by name; skills that ship scripts appear as commands | GIN-2810 |
| `which`, `type`, `ls /bin` | Truthful; only granted tools exist | GIN-2810 |
| Editing files | Every primitive is a file: `/issues/<key>.md` with front matter, `/tables/<t>.csv`, `/docs/<slug>.md`, `.ics`, `.eml`, `/chat/<channel>.jsonl`, read-only `/approvals/pending/<id>`; lossless round trips | GIN-2811 |
| `sudo <command>` | Creates an approval request with the agent's reason (`sudo -m "why"`) and the exact change set; returns the request ID at once. It grants nothing by itself | GIN-2812 |
| `ls -l`, `whoami`, `id`, `groups` | Real effective permissions from the authorization engine (read, write, create, delete, needs approval); identity, on-behalf-of, Spaces and grants | GIN-2812 |
| `crontab`, `at` | Governed routines with a cron trigger, or a one-off scheduled run | GIN-2813 |
| `cmd &`, `nohup`, `jobs`, `ps`, `kill`, `wait` | Background durable runs; the agent's runs and routines; cancel; wait for a run or an approval within budget | GIN-2813 |
| `tail -f`, `watch` | A bounded `wait_for_event` on that object | GIN-2813 |
| `curl`, `wget` | Governed fetch on `crates/net` with the egress allowlist. GET and HEAD are reads; POST, PUT, PATCH and DELETE to external hosts are external sends. `--connection <name>` injects auth through the credential broker; a literal token in `-H` is refused | GIN-2814 |
| `mail`, `sendmail`, `write`, `wall` | External sends through a mail connection; DM or channel posts, all governed | GIN-2814 |
| `ruby -e`, `ruby file.rb`, `cmd \| ruby -ne` | mruby Code Mode as a shell command: same sandboxed guest, same budgets, `File.read` and `File.write` through the overlay | GIN-2815 |
| `pdftotext`, `xlsx2csv`, `pandoc`, `typst compile`, `convert`, `csvkit`, `bc`, `base64`, `zip`, `uuidgen` | The extractor, renderer and image worker under familiar names, with the flags people use most; `--help` says where we differ | GIN-2816 |

Notes:

- **One reversal.** Emulating `curl` and `wget` is now in scope. Earlier advice was to refuse `curl`;
  under the decision to emulate a computer it is a familiar front end to governed fetch, with the same
  egress rules, untrusted-content marking and external-send gates (GIN-2814).
- `sudo` on a hard-denied action says it is never allowed. Permission bits in `ls -l` come from the
  same authorization engine as enforcement, never a copy, and vectors check them against authz
  decisions (GIN-2812).
- A routine's trigger is never consent: every run still goes through policy. Background runs are
  metered, capped per agent, and appear on Home and in the event log (GIN-2813).
- Without an explicit `git commit`, the run still commits its overlay at the end. The git commands are
  the explicit, reviewable route. There is no push, no remotes, no branches and no rebase; real Git is
  `/repos` (read-only) or a computer (GIN-2809).
- `ruby` stays the only scripting runtime; `python` and `node` refuse with a suggestion to use `ruby`
  (GIN-2815).

## Real-life scenarios

These scenarios come from ordinary company work and drove the last set of tickets (GIN-2818 to
GIN-2828). Each row shows what an agent without a computer types, and which tickets make it work. Every
write in them lands through the overlay as a governed change set, and every external send follows the
preset table.

| Scenario | What the agent types | Tickets |
|---|---|---|
| **Monthly close** for a Belgian company: Peppol e-invoices in, supplier VAT checks, USD invoices, bank reconciliation | `ubl to-json /mnt/peppol/inbox/*.xml`, `vat check BE0123456789`, `fx convert 100 USD EUR --date 2026-11-30`, `sql "select … from bank.transactions t join invoices i on …"`, `ogm check`, then `git commit --review -m "November close"` | GIN-2826, GIN-2823, GIN-2802, GIN-2825, GIN-2803 |
| **Lead enrichment** for 300 leads: read each website, update the CRM, draft a personal email | `sql "select id, website from leads" --csv \| parallel -P 8 --resume 'curl -sL {website} \| llm extract --schema company.json'`, then drafts as `.eml`; the sends go out as one batch approval with a sample | GIN-2820, GIN-2814, GIN-2818, GIN-2811, GIN-2806 |
| **Support triage** on a shared inbox | `m=$(next /mnt/mail/support)`, `cat $m \| llm classify billing/tech/other --json`, write `/issues/new.md`, or `handoff $m --to billing -m "refund"` | GIN-2824, GIN-2818, GIN-2811 |
| **Field voice notes and photos** from Telegram | `transcribe /chat/field/attachments/note.ogg`, `exiftool photo.jpg` (GPS, time), `describe photo.jpg "what is damaged?"`, then an issue with the photo attached | GIN-2819, GIN-2811 |
| **Editing the CFO's spreadsheet** without breaking it | `xlsx set budget.xlsx Q3!B12 4500`, `xlsx recalc budget.xlsx`, `xlsx diff`, `git diff`, `git commit -m "Q3 marketing to 4,500"` | GIN-2822, GIN-2809, GIN-2800 |
| **Onboarding** a new hire | `docx-fill contract.docx hire.json > /files/hr/contract.docx`, `pdf-form fill form.pdf hire.json --flatten`, `pdf merge signed/*.pdf`, `at "monday 09:00" <<< 'write <new-hire> "First-week check-in"'` | GIN-2821, GIN-2813, GIN-2814 |
| **Contract review** of a supplier's new version, across 200 contracts | `diff --words v1.docx v2.docx`, `redline v1.docx v2.docx > changes.docx`, `clauses *.pdf \| rg -i "termination"`, `deadlines contract.pdf`, then confirmed `at` reminders | GIN-2827, GIN-2801, GIN-2818, GIN-2813 |
| **KPI dashboard**, refreshed every Monday | `sql "select … from stripe.charges join ga.sessions … join deals …"`, `render chart`, `artifact publish kpi/ --space Sales`, `artifact refresh --every "mon 08:00"` | GIN-2823, GIN-2802, GIN-2803, GIN-2828 |
| **"What happened this week?"** | `sql "select * from events where ts > ts('last monday')" \| llm summarize`, `tail /var/log/audit` | GIN-2823, GIN-2818, GIN-2808 |
| **Two agents on one inbox** | `claim /mnt/mail/support/123.eml`; the other agent's `ls -l` shows `claimed by … until …`; `handoff … --to <person>` | GIN-2824, GIN-2812 |
| **A wrong bulk edit** of 400 rows | Before: `snapshot /tables/leads`, `--dry-run`, `git commit --review`. After: `git revert <changeset>` or `snapshot restore` | GIN-2825, GIN-2809, GIN-2800 |
| **Website monitoring** | `crontab -e` with `curl -sf https://example.com/health \|\| write ops "site down"`, `certcheck example.com`, `dig example.com` | GIN-2813, GIN-2814, GIN-2826 |
| **Marketing visuals** | `imagine "spring banner" --size 1200x628`, `convert banner.png -resize 600x`, `exiftool --strip`, `artifact publish` | GIN-2819, GIN-2816, GIN-2828 |

The capabilities behind the scenarios:

| Ticket | Capability | Key rules |
|---|---|---|
| GIN-2818 | `llm` in pipelines: classify, extract with a schema, summarise, translate; `--each` with bounded concurrency; `app.llm` | Model aliases from the app-owned catalog; every call counts against the run and workspace AI budget; input is data, output is untrusted; prompts and cost logged in run history |
| GIN-2819 | `transcribe`, `ocr`, `describe`, `imagine`, `exiftool`; chat attachments as files | Providers from the catalog, with a clear message when none is configured; metered; generated images labelled as AI-generated; media parsing in the sandboxed worker |
| GIN-2820 | `xargs -P` and `parallel`, resumable as durable runs; batch approval with a random sample | Every item still goes through policy and the floor; an approval covers exactly the listed items; caps per preset; an agent never approves its own batch |
| GIN-2821 | `tmpl`, `docx-fill`, `xlsx-fill`, mail merge with `--each`, `pdf-form`, `pdf merge`, `split`, `stamp` and the like | Sandboxed worker; missing template fields fail and are listed, never left blank |
| GIN-2822 | `xlsx get`, `set`, `recalc`, `diff` on IronCalc or an equivalent | Keeps formulas, formatting and other sheets; unsupported features preserved and reported; output is a new revision |
| GIN-2823 | Connection data (`stripe.charges`, `bank.transactions`) and the event log (`events`, `audit`) as SQL tables; natural time expressions | Backed by routine-synced snapshots, never live API calls inside a query; on-behalf-of and connection scopes apply before any row is exposed; snapshots follow export and retention rules |
| GIN-2824 | `claim`, `flock`, `handoff`, `next <queue>` | Leases expire and are logged; a lease never grants permissions; humans can always override |
| GIN-2825 | `--dry-run` and `set -n`; `git commit --review`; bulk-edit warnings; `snapshot` and `snapshot restore` | Policy can require review above a threshold; snapshots expire and are workspace data |
| GIN-2826 | `xq`, `xmllint`, `ubl`, `peppol send`, `vat check`, `kbo lookup`, `iban check`, `ogm`, `fx convert`, locale `numfmt`, `dig`, `whois`, `certcheck` | Every lookup through `crates/net` and egress policy; `peppol send` is an external send; every utility is pure and has vectors |
| GIN-2827 | `diff --words`, `redline` to DOCX tracked changes, `clauses`, `deadlines` | Sandboxed worker; deadlines are suggestions, and creating reminders is an explicit governed action |
| GIN-2828 | `artifact new`, `preview`, `publish`, `versions`, `rollback`, `refresh` | Follows [artifacts-and-forms.md](artifacts-and-forms.md): separate user-content origin, mruby `endpoint` logic only, no artifact-owned storage; widening visibility is `exposure_widening` |

## Security and isolation

| Rule | How |
|---|---|
| **Budgets on every script** | Steps or fuel, wall time, output size, loop iterations, recursion depth. A runaway loop ends with a clear error, not a timeout |
| **No host exec** | Every shell command is a built-in over the VFS. No process is ever spawned for an agent command, except the sandboxed workers and the mruby guest |
| **Parsers out of process** | Extractor and renderer run as sandboxed children: seccomp, `RLIMIT_AS` and `RLIMIT_CPU`, a parent-death signal, a watchdog, no network |
| **Bomb caps** | Caps on output size and decompression ratio (zip bombs), on page and sheet counts, and on image dimensions |
| **SQL limits** | DataFusion `MemoryPool` cap, time limit, row limit; permission filter before scan |
| **Egress** | Only through `crates/net`: non-global addresses dropped, IP literals refused, redirects re-validated, response cap. Per-workspace allowlist. The render sidecar is stateless |
| **Governed writes** | All writes go through the overlay and one change set. Scoping, policy, approvals, the floor, on-behalf-of access and audit apply unchanged |
| **Untrusted content** | Extracted, fetched and rendered-from-web content carries the run's taint for approval purposes |
| **Workspace binding** | The overlay and every mount assert the agent's workspace (audit P0 #3) |
| **AI budget** | `llm`, `transcribe`, `ocr`, `describe` and `imagine` count every call against the run and workspace AI budget and stop with a clear message when it runs out |
| **Batches** | A batch approval covers exactly the listed items; each item still passes policy and the floor |

## Testing

- **Golden cases with `expected_fix` (GIN-2798).** The 737 PHP vectors in `tests/conformance/vfs-shell/`
  (PR #21) record PHP exactly, including its bugs. Every vector that encodes an audited defect is
  marked `expected_fix`, with a one-line reason and the fixed expected output. Rust must match PHP
  exactly on every other vector and produce the fixed output on these. The defects come from the
  [2026-11 VFS audit](../architecture/vfs-agent-friendliness-audit-2026-11.md) §1 and §3:
  - writes that rebuild content from a truncated read (`vfs_patch` on `/docs` and `/files`, `>>`,
    `tee -a`, `tar -x`, `unzip`);
  - exit codes that come only from exceptions;
  - newlines not treated as separators;
  - multi-argument `rm` and `mkdir` acting on the first argument only;
  - filters that ignore their file arguments (`cut f.csv`);
  - Code Mode reading `ok:false` as success, and `vfs_exec` typed read but mutating;
  - stdout serialised three times in the `vfs_exec` envelope;
  - `jq select` supporting only `==`;
  - positional `diff` with no `diff -u`.

  Some audit items are already fixed in PHP. Each defect is checked against the current vectors before
  it is marked.
- **Vectors for the new grammar (GIN-2799).** Language-neutral cases in the same
  `opencompany.vfs-shell/v1` format. Expected output comes from real bash where bash defines the
  behaviour, and from this doc where we deliberately differ (no host exec, budgets).
- **Overlay vectors (GIN-2800).** Read-your-writes, conflicts with a diff, denial partway through a
  run, one approval for a multi-file script, atomic apply and revert.
- **Mount vectors (GIN-2805).** Browse, read, write and denial for every mount.
- **Extractor and renderer.** A fixture corpus of real PDF and Office files with expected text;
  hostile files (zip bombs, malformed PDFs) that must fail inside their limits; fuzzing of the worker
  protocol.
- **Ergonomics vectors (GIN-2808 to GIN-2816).** Each file format (issue markdown, table CSV, `.ics`,
  `.eml`, chat JSONL) has read, write, create, delete, conflict and denial cases, plus a lossless round
  trip. `ls -l` permission bits are checked against the authorization vectors. `sudo`, `curl` and the
  `/bin` commands have cases that prove they produce the same decisions as the underlying tool.
- **Scenario vectors (GIN-2818 to GIN-2828).** The business utilities are pure and each has vectors.
  Template fills, PDF forms, spreadsheet edits and redlines have fixture files with expected output.
  Batch approval, claims and dry runs have cases for partial approval, expired leases and "nothing
  committed".
- **SQL.** Permission cases that prove unreadable rows and Tables are never registered; memory and row
  limit cases.
- **Evals.** The VFS and Code Mode evals gain office tasks done without a computer: summarise a PDF
  from Drive, reconcile two spreadsheets with SQL, render a report, follow up after a wait, and the
  [real-life scenarios](#real-life-scenarios) above. They run on
  the Rust backend before cutover where the feature is in R4, and after it otherwise.

## Order of work

R4 means the rewrite's "VFS, tools and Code Mode" milestone; "after cutover" means after R7.

| Order | Ticket | Work | When |
|---|---|---|---|
| 1 | GIN-2798 | Mark audited defects `expected_fix` in the golden cases | **Now, urgent:** the `vfs-shell` port (GIN-2780) is in flight |
| 2 | GIN-2799 | Full shell grammar in `crates/vfs-shell` | R4. The parser and executor are built for the full grammar from the start |
| 3 | GIN-2800 | Copy-on-write overlay, one change set per run | Starts in R4; committing into change sets lands with R5 |
| 4 | GIN-2801 | Text projections in the sandboxed extractor | R4, highest value |
| 5 | GIN-2802 | `sql` and `app.sql` on DataFusion | After cutover |
| 6 | GIN-2803 | `app.render.*` in the sandboxed worker | After cutover; Typst PDF may land earlier with Docs export |
| 7 | GIN-2804 | Durable routine steps, `app.state`, `job` profile | After cutover, on top of R5 routines |
| 8 | GIN-2805 | Missing mounts | `/issues` with R5; the rest after cutover |
| 9 | GIN-2806 | Web fetch and the optional render sidecar | Fetch with R6; the sidecar after cutover |
| 10 | GIN-2807 | WASI spike | After cutover, low priority |
| 11 | GIN-2808 | Persistent session, standard folder layout, orientation message | Session state in R4 with the grammar; the folders and orientation after cutover |
| 12 | GIN-2811 | Everything is a writable file | After cutover, on the overlay and the new mounts |
| 13 | GIN-2809 | Git-style interface over the overlay and change sets | After cutover, on the overlay |
| 14 | GIN-2812 | `sudo` as an approval request, truthful `ls -l`, `whoami` | After cutover |
| 15 | GIN-2810 | Every tool as a `/bin` command | After cutover |
| 16 | GIN-2815 | `ruby -e` as a shell command | After cutover |
| 17 | GIN-2816 | Familiar utility names | After cutover, as the extractor and renderer land |
| 18 | GIN-2814 | `curl`, `wget`, `mail` and chat front ends | After cutover, on fetch and connections |
| 19 | GIN-2813 | `crontab`, `&`, `ps`, `kill`, `wait` on routines | After cutover, on durable routine steps |
| 20 | GIN-2818 | `llm` command and `app.llm` | After cutover; early, because most scenarios use it |
| 21 | GIN-2825 | Dry runs, review before commit, snapshots | After cutover, on the overlay and the git interface |
| 22 | GIN-2824 | Claims, leases and locks | After cutover |
| 23 | GIN-2823 | Connection data and the event log as SQL tables, natural time | After cutover, on `sql` |
| 24 | GIN-2820 | Parallel resumable batches and batch approval | After cutover, on durable routine steps |
| 25 | GIN-2822 | XLSX editing with formulas on IronCalc | After cutover, in the sandboxed worker |
| 26 | GIN-2821 | Templating, mail merge, PDF forms and PDF editing | After cutover, in the sandboxed worker |
| 27 | GIN-2827 | Document diff, redline, clauses, deadlines | After cutover, on extraction and `llm` |
| 28 | GIN-2826 | Business utilities: Peppol/UBL, VIES, KBO, IBAN, OGM, FX, network checks | After cutover; cheap, can run in parallel with the rest |
| 29 | GIN-2819 | Audio and vision: `transcribe`, `ocr`, `describe`, `imagine`, `exiftool` | After cutover |
| 30 | GIN-2828 | `artifact` commands with routine-driven refresh | After cutover, on `/artifacts` and Artifacts v1 |

### What we won't build

- Host process execution of any kind for agent commands. Familiar names such as `curl`, `git`,
  `sudo` and `ruby` are built-ins over the governed pipeline, never real host programs.
- A Python or JavaScript Code Mode runtime (needs its own product decision).
- DuckDB, in process or out.
- A sidecar browser with logins, cookies or persistent profiles. Sessions belong on a computer.
- Read-write Git (`push`, hooks) without a computer.
- Exact Office layout fidelity. That needs LibreOffice on a computer.
- A local OCR engine as a requirement. It stays optional.
- Any write path that skips the overlay and the change set.

## Sources

- [Product Direction](../PRODUCT_DIRECTION.md), pillars 2, 3 and 5.
- [Rewrite plan](laravel-rust-rewrite.md): VFS, mruby, R4, crates layout, testing, risks.
- [VFS agent-friendliness audit](../architecture/vfs-agent-friendliness-audit-2026-11.md) §1, §2.11, §3.
- [Computer provider contract](../architecture/computer-provider-contract.md): computerless mode, VFS
  projection.
- [Unified VFS overview](unified-vfs-overview.md): the extraction stance this page reverses for
  cheap formats.
- [Bowerbird boundary](bowerbird-boundary.md).
- `config/code.php`: Code Mode profiles.
- `tests/conformance/vfs-shell/`: the PHP golden cases (PR #21).
- Linear: GIN-2797 and children GIN-2798 to GIN-2828.
