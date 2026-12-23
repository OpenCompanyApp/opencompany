# Example flows

Status: illustration. These flows show how the parts of the [Product Direction](../PRODUCT_DIRECTION.md) fit
together. Most of them cannot run yet. Use them as acceptance scenarios.

## Stories

| # | Who (preset) | Story | Flow |
|---|---|---|---|
| 1 | Solo founder (Personal) | "Chase my overdue invoices without me writing emails." | "@Ada chase invoices over 14 days" → one card with all drafted reminders → "Send all" or "Always for invoice reminders" → sent and logged on each invoice; replies land in Mail |
| 2 | Agency sales (Team) | "Website leads become deals and get a reply within 5 minutes." | Public form → script routine finds or creates the contact and creates a deal → an agent drafts a reply with a booking link → the manager approves the first send to a new domain, then "always" |
| 3 | Support lead (Team) | "Answer how-to tickets from our docs; escalate bugs." | Email → routine creates and classifies the ticket → how-to: a draft answer that a person sends; bug: an issue → a weekly sweep flags help pages that tickets showed are stale |
| 4 | Operations (agent with a computer) | "Download last month's supplier invoices from the vendor portal and file them." | The agent signs in with a login from the vault → a CAPTCHA raises a takeover card → "I'm done" → PDFs land in Files through the VFS → one row per invoice |
| 5 | Development team | "Fix the flaky checkout test." | "@Cursor fix the flaky checkout test" → approval the first time for this repository → a card follows the outside agent → the pull request comes back and the issue is linked |
| 6 | Finance admin (Company) | "Purchases over €500 need two approvers, and I want to know why something was blocked." | One policy rule → the purchase request goes to two approvers → "Why can't Ada buy this?" shows the reason |
| 7 | Account manager | "A live status page for client Acme." | "Make a status page for Acme" → a Page with open issues and milestones → "Share signed link" asks an admin → the client sees it live, and the link can be revoked |
| 8 | Home lab (connected host) | "Turn on the garage fan when it's hot." | Sensor event → routine → the fan action asks the first time, then offers "always" → a message: "Fan on, 31 °C" |
| 9 | Founder (Personal) | "A morning brief, and silence otherwise." | A read-only routine at 08:00 → overdue invoices, stale deals, today's meetings → nothing on quiet days |
| 10 | Agency (Team) | "When we win a deal, onboard the client." | See [below](#a-deal-is-won) |
| 11 | On-call engineer (Company) | "At 2 a.m., triage the outage, roll back safely, then fix the cause." | See [below](#an-incident-at-2-am) |
| 12 | Account executive | "After every call, the CRM updates itself." | Meeting ends → an agent proposes deal changes from the notes as a change set, plus a follow-up draft. Fields a person edited since are never overwritten |
| 13 | Sales operations | "New companies arrive enriched." | New company → a lookup fills industry, size and website as a change set, with its source |
| 14 | Sales lead | "Discounts over 20% need my OK." | An approval rule on the field. Any edit above 20%, by a person or an agent, becomes a proposal |
| 15 | Sales lead | "A Monday pipeline review I don't have to build." | A scheduled routine refreshes a pipeline Page and tells each owner about their stale deals |
| 16 | Product lead | "Triage happens before I look." | New issues get suggested labels, priority and duplicates. Nothing leaves triage without a person, unless a Space policy allows it |
| 17 | Engineer | "Hand an issue to an agent, keep ownership." | The agent is the delegate and a person stays the owner. The pull request links back to the issue |
| 18 | Engineering lead | "Cycle planning in 5 minutes." | A routine proposes the scope from priority, estimates and capacity. The lead applies all or part |
| 19 | Product and sales | "Customers hear back when their request ships." | An issue is done → a routine drafts a personal email per customer → one batch approval |

## A deal is won

Agency, Team preset. [Mockup of the run](../ui/mockups/avok-ui-2026-12.html#run).

1. A person moves the Acme deal to **Won**. That event starts a routine.
2. The routine proposes a new Space for the client. Creating a Space is structural, so a person approves it.
3. A second routine fills the Space: a draft project brief, a checklist of issues, and a folder on the Drive.
4. It prepares two signed links for the client: an intake form and a status Page. Both widen exposure, so they go
   to an admin as one card. The welcome email waits until the links are approved.
5. An agent with a computer creates the client in a tool that has no API. A sign-in code raises a takeover card.
6. The client fills in the form. The answers are untrusted input: the change to the brief is a suggestion that its
   owner reviews.

| Step | Class | Who approves |
|---|---|---|
| Create the Space | Structural | Account manager |
| Brief and checklist | Reversible edit | Nobody; it can be reverted |
| Folder on the Drive | External write | Asks the first time |
| Two signed links | Exposure | An admin, on one card |
| Welcome email | External send to a new domain | Account manager, the first time |
| Sign-in code | Takeover | Account manager |
| Intake form | Untrusted event | Nobody; the resulting edit is a suggestion |

## An incident at 2 a.m.

A software company on the Company preset.

1. The uptime monitor calls a signed inbound webhook. The CI connection reports a deployment at 01:52.
2. A routine opens an incident issue, reads recent deployments and new errors, posts a summary and pages the
   on-call engineer. The alert text is quoted as untrusted.
3. An agent with a computer investigates in read-only mode, reproduces the error and recommends a rollback.
4. The rollback is an external action on production, so the policy asks two approvers: the on-call engineer from a
   phone, and the engineering lead.
5. The public status Page updates. Its template was approved earlier; the routine only changes its data.
6. The lead asks an outside coding agent for the fix. The repository was approved earlier. A person reviews and
   merges the pull request.
7. A routine drafts the post-mortem from the event log.

## A script routine

An example of deterministic work without a language model. The `app.*` names are placeholders, not a final API.

```ruby
# trigger: form.submitted. The payload is untrusted, and the form already checked its shape.
lead    = ctx.event.payload
email   = lead["email"].downcase
contact = app.crm.contacts.find(email: email) ||
          app.crm.contacts.create(name: lead["name"], email: email, source: "website")
deal    = app.crm.deals.create(title: "#{lead["name"]}: website inquiry",
                               contact_id: contact["id"], stage: "new")

app.threads.post("#sales", "New lead: #{contact["name"]}")
{ contact: contact["id"], deal: deal["id"] }
```

All of these writes are reversible, so they apply without an approval and can be reverted per run.
