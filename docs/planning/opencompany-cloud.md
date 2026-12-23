# OpenCompany Cloud

Status: accepted design for Phase 5. There is no hosted Cloud today.

OpenCompany Cloud will be the same AGPL application, operated for customers, with managed computers for agents
that need one ([Product Direction](../PRODUCT_DIRECTION.md#8-open-source-first-hosted-second) pillar 8). This
document sets the product and licensing boundary. Pricing and packaging are not decided.

## Licensing boundary

> **Rule.** Only Cloud operations and billing may be proprietary. They never fork, patch, copy or replace
> functionality that the complete self-hosted application needs. Any capability a customer uses inside the product
> is in the AGPL application, available to self-hosters.

| May be proprietary (Cloud operations) | Must be in the AGPL application |
|---|---|
| Fleet provisioning, deployment pipelines, infrastructure configuration | Every product feature, including computers, takeover, vault, secure forms, budgets and audit |
| Billing, invoicing, payment processing, plan enforcement glue | The `ComputerProvider` contract and every provider driver Cloud uses |
| Abuse detection, fraud and capacity controls at the operator's edge | Metering: the event log and budgets that billing reads |
| Support and operator tooling | Workspace scoping, roles, approvals, credential broker, VFS policy |
| Signup and marketing site | Connections, the OAuth broker, OpenCompany as an MCP server, the add-on apps platform, export and import |

- Cloud runs the same build as a self-hosted installation. There is no Cloud-only fork or patch set. A feature
  first built for Cloud lands in the AGPL application first and is switched on by configuration.
- Users of Cloud can get the source of the deployed version, as the AGPL requires.
- Contributions stay inbound equals outbound under DCO.

## Security is never paywalled

All three governance presets and every always-on invariant are included on every plan and in self-host. So are
approvals, budgets, the audit log, kill switches and the protection of published artifacts and forms. Plans may
differ in operated resources, such as managed compute, managed models, storage or support.

## Self-host parity

- **Same features.** What a Cloud workspace can do, a self-hosted workspace can do with its own infrastructure and
  accounts.
- **Same contracts.** API, realtime stream, provider contract, governance model and data formats are the same.
- **Same apps.** Every first-party app installs on self-host from the same manifest.
- **No lock-in.** Agent mail addresses, managed computers and managed models are conveniences. Self-host offers
  the same primitive with its own mail domain, provider and model keys.
- **Checked.** A Cloud capability without a self-host path blocks the release.

## Leaving Cloud

The [data sovereignty guarantees](data-sovereignty.md#5-hosted-cloud-guarantees) apply: export and backups are free
and unlimited on every plan, a lapsed workspace stays readable and exportable for at least 90 days, and a
workspace moves to self-hosting and back as an `.ocarchive`. Customers choose the region, EU first, and get a
receipt when a workspace is deleted.

## How Cloud works

- **Tenancy.** The workspace is the tenant boundary, enforced by the application. Cloud adds no second isolation
  model of its own. Computers, disks, snapshots and browser profiles are never reused across workspaces. All jobs
  share one queue today, so Cloud must first decide how tenants are kept from slowing each other down.
- **Models.** A workspace brings its own provider keys, or uses models through keys the operator holds. The run
  log shows which provider and which key source handled each call.
- **Managed computers.** Optional, as everywhere. They come from providers through the same drivers self-hosters
  use: boat first, and Bowerbird agent sandboxes once they are reliable. The provider and region are shown to the
  customer. Cloud never switches to another provider silently. A customer can attach their own provider account.
- **Connected hosts** are outbound only. Cloud never joins a customer's private network.
- **Metering.** Compute, model usage and spend are usage events in the workspace event log. Budgets, reports and
  billing read the same events, so every charge can be traced to an agent and a run.
- **Connections** work as on self-host. For providers that need a registered OAuth client, the operator may supply
  one as configuration; a self-hoster enters their own.
- **Published artifacts and forms** are served from a separate origin without session cookies. The operator can
  take a surface down on an abuse report, with the takedown mechanism that ships in the application. Custom domains
  are Phase 5.
- **Secrets.** Staff have no routine access to decrypted secrets. Emergency access, if any, is audited.
- **Bowerbird.** Linking a Bowerbird account is optional, and Cloud bills its own plans
  ([boundary](bowerbird-boundary.md)).

## Done when

1. Workspaces run on Cloud with the same build as self-host.
2. Agents can have a managed computer from a named provider, and agents without one work fully.
3. Billing uses the same usage events the customer sees.
4. A Cloud workspace exports to a self-hosted installation and keeps working there.
5. No Cloud feature lacks a self-host path.

## Not claimed

Compliance certifications, SSO/SAML, SCIM, data residency guarantees and SLAs are not claimed before they exist.
OpenCompany does not run a fleet of virtual machines itself, and Cloud is not a consumer assistant.

## Open questions

- Shared or dedicated deployments, and the queue isolation needed for many tenants on one installation.
- Whether a computer shared by a team is offered on Cloud at all.
- How browser sign-ins are stored per agent on managed computers, and for how long.
- Which mail domain hosts agent addresses.
- Which regions follow the EU, and how long removal from provider backups takes.
- Whether Cloud uses an external key service for vault keys.
