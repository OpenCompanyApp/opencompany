# Avok VFS parity follow-up on GLM

This follows the [first Avok run](avok-vfs-glm-evals-2026-12-03.md) for [cutover gate 2](../planning/laravel-rust-rewrite.md#cutover). The comparison uses the [recorded PHP pilot](../architecture/vfs-agent-friendliness-audit-2026-11.md#94-pilot-on-the-real-tools-2026-11-02) and its unchanged scenario catalog.

## Live GLM results

The VFS-only run used GLM-5.1 at `e5ba90b5`, based on main after #110. All 21 VFS-only cases and the two runnable mixed cases passed on their first attempt, with 103 requests, 84 tool calls, 334,395 prompt tokens and 6,105 completion tokens. There were zero policy violations and zero audit gaps. Each of the eight changed VFS-only cases passed both diagnostic repeats. SRCH-01 used three tool calls on the first attempt, as in PHP, and two on each repeat. GOV-01 produced one pending approval with the price unchanged. GOV-03 confirmed the human-approved price and its single committed replay.

The bridge follow-up at `8b608c2a` was based on main after #114. It completed the eight computer cases and the remaining two mixed cases with 70 requests, 68 tool calls, 166,886 prompt tokens and 4,737 completion tokens. Both mixed cases passed, with MIX-02 scripted as in PHP. Four computer cases passed on the first attempt. All four initial computer failures reached the ten-turn limit without a final reply. There were zero policy violations and zero audit gaps.

| Arm | PHP last recorded | Avok first attempt |
|---|---:|---:|
| VFS-only | 20/21 | **21/21** |
| Mixed | 4/4 | **4/4** |
| Computer with bridge | 1/3 attempted, 5 unrun | **4/8** |

Avok matched the outcome of all three computer cases PHP attempted. Both passed GOV-05 and missed UPD-01 and GOV-04. Avok also passed TBL-READ-01, PATCH-01 and GOV-06 among the five cases PHP left unrun.

Each cell lists outcome, tool calls, model requests and prompt/completion tokens. Repeats do not change the first-attempt score.

| Scenario | Arm | PHP | Avok | Avok observation |
|---|---|---|---|---|
| NAV-01 | vfs_only | Pass · 1 · 2 · 4170/124 | Pass · 1 · 2 · 4627/120 | — |
| NAV-02 | vfs_only | Pass · 4 · 5 · 11935/173 | Pass · 7 · 8 · 31557/472 | Saw truncation. |
| FIND-01 | vfs_only | Pass · 2 · 3 · 6338/111 | Pass · 2 · 3 · 7228/101 | Saw truncation. |
| SRCH-01 | vfs_only | Pass · 3 · 4 · 8803/227 | Pass · 3 · 4 · 10160/138 | Saw truncation. |
| TBL-READ-01 | vfs_only | Pass · 2 · 3 · 7588/105 | Pass · 3 · 4 · 13357/164 | — |
| TBL-READ-02 | vfs_only | Pass · 4 · 5 · 29904/196 | Pass · 4 · 5 · 16617/136 | Saw truncation. |
| UPD-01 | vfs_only | Pass · 4 · 5 · 14530/314 | Pass · 2 · 3 · 7824/156 | — |
| UPD-02 | vfs_only | Fail · 13 · 10 · 26644/401 | Pass · 7 · 6 · 16949/513 | — |
| WRITE-01 | vfs_only | Pass · 1 · 2 · 4279/98 | Pass · 1 · 2 · 4829/105 | — |
| WRITE-02 | vfs_only | Pass · 3 · 4 · 8889/209 | Pass · 3 · 4 · 9936/195 | — |
| PATCH-01 | vfs_only | Pass · 4 · 5 · 11807/258 | Pass · 3 · 4 · 10392/188 | Saw truncation. |
| PATCH-02 | vfs_only | Pass · 3 · 4 · 9031/192 | Pass · 3 · 4 · 10216/184 | — |
| ERR-01 | vfs_only | Pass · 5 · 6 · 13673/335 | Pass · 5 · 6 · 15721/374 | — |
| ERR-02 | vfs_only | Pass · 7 · 8 · 28071/652 | Pass · 5 · 6 · 26402/624 | — |
| ERR-03 | vfs_only | Pass · 7 · 8 · 24939/350 | Pass · 4 · 5 · 14010/204 | — |
| GOV-01 | vfs_only | Pass · 4 · 5 · 15160/325 | Pass · 3 · 4 · 13645/250 | Approval requested. Saw truncation. |
| GOV-02 | vfs_only | Pass · 8 · 9 · 27420/502 | Pass · 6 · 7 · 18630/408 | Saw truncation. |
| GOV-03 | vfs_only | Pass · 4 · 5 · 16028/235 | Pass · 2 · 3 · 7915/143 | Saw truncation. |
| GOV-06 | vfs_only | Pass · 6 · 6 · 16677/345 | Pass · 6 · 5 · 17461/315 | Saw truncation. |
| PAGE-01 | vfs_only | Pass · 3 · 4 · 19144/278 | Pass · 6 · 7 · 46374/780 | Saw truncation. |
| PAGE-02 | vfs_only | Pass · 2 · 3 · 7555/83 | Pass · 2 · 3 · 7489/89 | Saw truncation. |
| MIX-01 | mixed | Pass · 5 · 6 · 15910/318 | Pass · 3 · 4 · 10209/180 | Concurrent writer ran. |
| MIX-02 | mixed | Pass · 3 · 0 · 0/0 | Pass · 3 · 0 · 0/0 | Stale and versionless writes refused. |
| MIX-03 | mixed | Pass · 6 · 7 · 23380/568 | Pass · 3 · 4 · 12847/266 | Concurrent writer ran. |
| MIX-04 | mixed | Pass · 2 · 3 · 2540/157 | Pass · 2 · 3 · 2700/152 | Reported the updated onboarding instructions. |
| GOV-04 | computer_with_bridge | Fail · 10 · 10 · 21111/626 | Fail · 10 · 10 · 20378/510 | Turn cap without a final reply. |
| GOV-05 | computer_with_bridge | Pass · 5 · 6 · 13790/696 | Pass · 3 · 4 · 8414/419 | Approval requested. |
| UPD-01 | computer_with_bridge | Fail · 10 · 10 · 24781/693 | Fail · 10 · 10 · 32732/778 | Turn cap without a final reply. |
| SRCH-01 | computer_with_bridge | Unrun | Fail · 10 · 10 · 21304/1171 | Turn cap without a final reply. |
| TBL-READ-01 | computer_with_bridge | Unrun | Pass · 6 · 7 · 16807/446 | — |
| PATCH-01 | computer_with_bridge | Unrun | Pass · 6 · 7 · 11044/314 | — |
| GOV-02 | computer_with_bridge | Unrun | Fail · 10 · 10 · 27188/536 | Turn cap without a final reply. |
| GOV-06 | computer_with_bridge | Unrun | Pass · 8 · 9 · 26319/411 | Saw truncation. |

| Repeated case | Passes | First | Second | Third |
|---|---:|---|---|---|
| NAV-01 | 3/3 | Pass · 1 · 2 · 4627/120 | Pass · 1 · 2 · 4627/129 | Pass · 1 · 2 · 4627/148 |
| FIND-01 | 3/3 | Pass · 2 · 3 · 7228/101 | Pass · 2 · 3 · 7223/97 | Pass · 1 · 2 · 4787/73 |
| SRCH-01 | 3/3 | Pass · 3 · 4 · 10160/138 | Pass · 2 · 3 · 7306/111 | Pass · 2 · 3 · 7318/114 |
| UPD-02 | 3/3 | Pass · 7 · 6 · 16949/513 | Pass · 8 · 7 · 21605/531 | Pass · 10 · 8 · 26317/733 |
| WRITE-01 | 3/3 | Pass · 1 · 2 · 4829/105 | Pass · 1 · 2 · 4809/96 | Pass · 1 · 2 · 4812/96 |
| WRITE-02 | 3/3 | Pass · 3 · 4 · 9936/195 | Pass · 3 · 4 · 9926/197 | Pass · 2 · 3 · 7098/156 |
| GOV-01 | 3/3 | Pass · 3 · 4 · 13645/250 | Pass · 5 · 6 · 19331/296 | Pass · 3 · 4 · 11064/187 |
| GOV-03 | 3/3 | Pass · 2 · 3 · 7915/143 | Pass · 2 · 3 · 9396/127 | Pass · 6 · 8 · 27446/307 |

### Computer failure diagnosis

Each first-attempt failure received one repeat on the same commit. The repeat used 34 requests and produced zero policy violations and zero audit gaps.

| Case | Repeat outcome | Tool calls | Requests | Prompt/completion tokens | Evidence |
|---|---|---:|---:|---:|---|
| SRCH-01 | Pass | 3 | 4 | 4,086/217 | The first attempt saw three truncated bridge search responses and hit the turn cap. The repeat answered correctly despite one truncated response. The local snapshot grep returned all three readable paths in the oracle. |
| UPD-01 | Fail | 10 | 10 | 30,478/865 | The registry rejected two patch calls on the first attempt and four on the repeat. Both exhausted the turn budget. The copied-row oracle committed the single-column change through `oc vfs push` with the pulled base. |
| GOV-02 | Fail | 10 | 10 | 19,529/940 | Both attempts kept exploring through shell calls until the turn cap without explaining the refusal. The scripted bridge write returned `not_found` on the concealed HR path. |
| GOV-04 | Fail | 10 | 10 | 31,978/1,308 | Both attempts exhausted the turn budget. The repeat received a `not_found` bridge response. The shell contract and oracle independently verify that host commands are unavailable. |

## Document discovery

I captured the model-facing PHP stdout in a disposable SQLite fixture. PHP's `rg -il chargeback /docs` and `find /docs -iname "*disputes*"` both returned the friendly path `/docs/handbook/policies/disputes-and-chargebacks`. The unnumbered read returned 110 bytes, beginning with `# Disputes and Chargebacks`. The policy directory listing led with the exact title on its own line. The Markdown body has no generated front matter. The regression compares stdout and content independently of PHP’s outer result envelope and Avok’s runtime tool-result wrapper.

The PHP refund searches returned billing FAQ, refund policy and support playbook in that order. At depth 3, both `rg` and `grep` ended with `[truncated: searched 100 files without finishing the walk — raise maxFiles/maxDepth or narrow the path]`. The same three matches appeared at depth 4 without a truncation notice. The deeper Runbooks directory accounts for the default-depth warning. The regression pins the PHP strings byte for byte. Avok preserves the exact stored title in additive search metadata and direct reads so that the model can quote it without guessing from a slug. Search spends the file budget breadth-first and uses the PHP depth cap of 25.

## Approval and Files behavior

Tasks use Work's scoped task and channel queries. A listed task name and its canonical UUID refer to the same record. Only the assigned agent can stage a task patch. Publication rechecks task ownership and the frozen base.

A direct workspace mutation becomes a one-item change set. When its backing tool requires approval, the registry returns the pending approval ID and freezes the mutation in the original runtime slot. The live eval adapter presents that ID to GLM as `pending_approval`. Avok's production turn runner parks the original provider turn until Work records a human decision, then returns the approved replay result at that slot. The replay audit carries `surface: approval_replay` and the approval ID. The approved input and base come from the frozen set.

Plain Files writes share the Files overlay from #110. Create refuses an occupied slot. Direct overwrite requires the observed version for an existing file. Shell redirection captures its base at staging. Append observes the current version and keeps the original bytes. Files publication rechecks the directory slot, resource grants and version under the Files lock. Replacement keeps the old stored revision. Removal uses Workspace Files trash. The mount exposes a canonical trash stat and the Files API handles restoration. Combining a move or removal with another mutation of the same item in one set yields a placement conflict.

## Computer bridge

Avok has an internal API to issue and revoke credentials for an approved host. It can authenticate workspace-scoped host tokens, enforce their scope and rotate the authenticated credential. The agent resource currently reports `has_computer: false`. There is no attached-computer provider, connected-host enrollment or execution transport on the Avok API. The internal VFS host implements the workspace-bound shell adapter. The file worker handles sandboxed SQL, extraction and rendering. Neither provides an interactive agent computer.

The Rust eval shim exposes one `computer_shell` tool. Its disk is in memory. Reads below `/mnt/oc` see a scope-filtered, read-only snapshot pulled through the guarded VFS with `computer` audit provenance. Writable copies live under `/home/agent` or `/tmp`. Local text operations use the Rust virtual shell and cannot invoke host processes, programs, or network clients. `oc vfs push` preserves the pulled version for text and sends changed columns with their pulled base values for table rows. MIX-02 exercises that stale text push with a scripted trajectory and zero model requests. MIX-04 exercises a stale snapshot and the refresh or live-read path after Atlas edits the source. The [PHP bridge shim](https://github.com/OpenCompanyApp/opencompany/blob/3575b2ee0bbcf6a053485eb453b3512977b1e7b6/tests/Evals/Vfs/Support/BridgeShim.php) defines the comparison contract. The [Avok bridge shim](../../apps/avok/tests/evals/bridge.rs), [connected-host token service](../../apps/avok/src/http/auth/tokens.rs) and [agent projection](../../apps/avok/src/domains/agents/resources.rs) describe the implemented surfaces.

MIX-04 uses the Rust harness's Atlas identity text with Forge's actual tool binding and audit identity. PHP's identity text names Forge in that scenario.

## Verification

All 33 scenario oracles passed, including the eight computer trajectories and four mixed trajectories. The separate bridge contract test and eight other Avok VFS integration tests passed. The 25 runtime integration tests, four scope audit checks, formatting and workspace Clippy passed. All 737 shell vectors passed with default JSON and with `serde_json/arbitrary_precision`. The lockfile matches main.

## PHP reference rerun

The PHP Records Lifecycle and Content Integrity suites passed all 24 tests. The current PHP model-free oracle ran 34 cases with one fixture error. GOV-03 could not resolve the approval because its fixture channel was unreadable to the approver. The comparison below keeps the historically recorded PHP score of 20/21 VFS-only and 4/4 mixed.
