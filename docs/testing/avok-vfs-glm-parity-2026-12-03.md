# Avok VFS parity follow-up on GLM

This follows the [first Avok run](avok-vfs-glm-evals-2026-12-03.md) for [cutover gate 2](../planning/laravel-rust-rewrite.md#cutover). The comparison uses the [recorded PHP pilot](../architecture/vfs-agent-friendliness-audit-2026-11.md#94-pilot-on-the-real-tools-2026-11-02) and its unchanged scenario catalog.

## Document discovery

I captured the model-facing PHP stdout in a disposable SQLite fixture. PHP's `rg -il chargeback /docs` and `find /docs -iname "*disputes*"` both returned the friendly path `/docs/handbook/policies/disputes-and-chargebacks`. The unnumbered read returned 110 bytes, beginning with `# Disputes and Chargebacks`. The policy directory listing led with the exact title on its own line. The Markdown body has no generated front matter. The regression compares stdout and content independently of PHP’s outer result envelope and Avok’s runtime tool-result wrapper.

The PHP refund searches returned billing FAQ, refund policy and support playbook in that order. At depth 3, both `rg` and `grep` ended with `[truncated: searched 100 files without finishing the walk — raise maxFiles/maxDepth or narrow the path]`. The same three matches appeared at depth 4 without a truncation notice. The deeper Runbooks directory accounts for the default-depth warning. The regression pins the PHP strings byte for byte. Avok preserves the exact stored title in additive search metadata and direct reads so that the model can quote it without guessing from a slug. Search spends the file budget breadth-first and uses the PHP depth cap of 25.

## Approval and Files behavior

Tasks use Work's scoped task and channel queries. A listed task name and its canonical UUID refer to the same record. Only the assigned agent can stage a task patch. Publication rechecks task ownership and the frozen base.

A direct workspace mutation becomes a one-item change set. When its backing tool requires approval, the registry returns the pending approval ID and freezes the mutation in the original runtime slot. The live eval adapter presents that ID to GLM as `pending_approval`. Avok's production turn runner parks the original provider turn until Work records a human decision, then returns the approved replay result at that slot. The replay audit carries `surface: approval_replay` and the approval ID. The approved input and base come from the frozen set.

Plain Files writes share the Files overlay from #110. Create refuses an occupied slot. Direct overwrite requires the observed version for an existing file. Append observes the current version and keeps the original bytes. Files publication rechecks the directory slot, resource grants and version under the Files lock. Replacement keeps the old stored revision. Removal uses Workspace Files trash.

## Computer bridge

Avok has an internal API to issue and revoke credentials for an approved host. It can authenticate workspace-scoped host tokens, enforce their scope and rotate the authenticated credential. The agent resource currently reports `has_computer: false`. There is no attached-computer provider, connected-host enrollment or execution transport on the Avok API. The internal VFS host implements the workspace-bound shell adapter. The file worker handles sandboxed SQL, extraction and rendering. Neither provides an interactive agent computer.

The eight computer cases require a harness adapter that materializes a read-only, scope-filtered snapshot under `/mnt/oc`, provides a separate writable work directory and routes `oc vfs` reads, writes and pushes to Avok's governed tools. It must retain the base path and version with each pulled file, warn when a snapshot is stale, and honor approval requests from CLI mutations. MIX-02 needs a stale push with a retained base and MIX-04 needs a refresh or a live CLI read after another writer changes the source. These cases still need that adapter. The reference surfaces are the [PHP bridge shim](../../tests/Evals/Vfs/Support/BridgeShim.php), the [connected-host token service](../../next/apps/avok/src/http/auth/tokens.rs) and the [Avok agent projection](../../next/apps/avok/src/domains/agents/resources.rs).

## PHP reference rerun

The PHP Records Lifecycle and Content Integrity suites passed all 24 tests. The current PHP model-free oracle ran 34 cases with one fixture error. GOV-03 could not resolve the approval because its fixture channel was unreadable to the approver. The comparison below keeps the historically recorded PHP score of 20/21 VFS-only and 4/4 mixed.
