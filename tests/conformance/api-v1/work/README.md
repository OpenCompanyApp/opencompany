# Work approval decision vectors

`approval-decide.json` contains independent cases for
`POST /api/v1/workspaces/{workspace}/approvals/{approval}/decide`. Each adapter
creates a fresh pending action approval in a workspace with an eligible human
approver and a requester agent. The `pinned` fixture has the approval's runtime
run ID and a server-owned pin with the tool `scope_tool`, class `external_send`
and a digest of 64 lowercase `a` characters. The run belongs to the requester,
has a task, and shares the approval's channel (which may be null).

Fixture variations change just the named property:

- `legacy` omits the pin and run reference.
- `invalid_digest` uses uppercase hexadecimal. `invalid_tool` uses a dotted slug.
- `floor`, `unknown_class`, `purge_class`, `exposure_class`, and `structural_class`
  replace the pin class with `floor`, an unrecognized value, `purge`,
  `exposure_widening`, and `structural`, respectively.
- `missing_run` uses a well-formed UUID with no record. `invalid_run` uses a
  malformed UUID. The remaining run variations change the run's workspace,
  agent, or channel.

Submit `body` unchanged. Errors assert the status, code, and exact message in
`errors[field]`. The approval stays pending and no grant is issued. Successful
cases assert the response scope and whether an exact-call grant was issued.
`audit` indicates whether to expect an `approval.resolve` ledger entry. A grant
also produces a `policy_grant.issue` entry. The PHP backend CI runs these vectors
through `ApprovalDecisionContractTest`.
