# OpenCompany authorization

`opencompany-authz` is the pure decision engine. See the [governance model](../../../docs/architecture/governance-model.md)
for product invariants and the [shared vectors](../../../tests/conformance/authorization/README.md)
for the current PHP decision contract.

- Call `decide(&Request, &Facts)` with authenticated identities and one
  workspace-scoped snapshot. Build the matching `facts::Context` for operations
  with extra facts, including the requested manager for agent creation.
  The caller supplies the current RFC 3339 instant for API key expiration.
- For tools, call `policy::classify` with the tool slug, trusted app registry
  metadata and install floor additions. Pass the class into `ToolContext`
  with the verified grants, explicit permission and run origin. The
  approval exemption is reserved for internal control flow. Every callback
  invoked from Code Mode needs its own classification and authorization.
- Use `audit_mode(action).records(decision.effect)` to decide whether to
  persist a decision before acting. Record `VERSION` and `policy_hash()?`
  with the decision. Store the reason code as the stable identifier.
- To append a ledger row, use `ledger::entry_hash` with the preceding hash
  and store the result of `ledger::redact_details` as the row's details.
  Verify historical rows with `ledger::stored_entry_hash` to hash the
  persisted details verbatim. Keep sequence validation, hash comparison
  and transactional append in the application, scoped by workspace.
- Implement query scopes using the same membership, grant and principal
  intersection rules as point checks. The caller must enforce parent
  workspace scope while loading nested channel and document facts.

Approval resolution preserves the PHP rule's historical check order for
legacy rows. Ordinary requests check the workspace boundary before the
actor-kind gate. Tool invocation checks the explicit deny and floor before
control-flow exemptions, and checks the human principal and trigger before
grants. A preset supplies defaults only. An agent never approves, a trigger
never supplies consent, and ordinary actions on behalf of a human are
checked against that human's access.

`vectors::facts` decodes shared v1 vectors after applying overrides. Empty
objects clear the corresponding map, matching the PHP runner's treatment
of an empty decoded array. All original vector files are run unchanged.

The PHP fixture recorder pins the policy fingerprint and ledger byte format.
Ledger details should use ordinary named keys and stable JSON values. PHP
compares numeric-looking map keys numerically when both sides are numeric,
which can yield inconsistent ordering when mixed with textual keys. Use
lists for numeric collections, and avoid using floating-point values where
an exact decimal or a historical database round trip matters. Unicode
width tables can vary between runtimes for newly assigned characters.
Verification hashes the stored redaction, so it does not depend on the
Unicode table used when the entry was appended.
