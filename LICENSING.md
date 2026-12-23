# Licensing FAQ

This page explains the license of the current source tree, which ships with the root `LICENSE.md`. Earlier versions keep
the license that was shipped with them. There is no packaged release yet.

## What license does OpenCompany use?

The complete self-hosted application is distributed under the **GNU Affero General Public License v3.0 only**
(`AGPL-3.0-only`), with the text in [LICENSE.md](LICENSE.md). AGPL is an OSI-approved open-source license.

A tag, archive, container, package, or binary is governed by the license and notices shipped with that exact
version. The license text controls; this FAQ does not replace or modify it.

## Can my company self-host OpenCompany?

Yes. AGPL permits commercial and non-commercial use, study, modification, self-hosting,
redistribution, and operation, subject to its conditions. The source license does not impose user,
workspace, agent, automation, or Run limits and does not require an OpenCompany Cloud account.

Support, managed infrastructure, service levels, and Cloud consumption may have commercial prices,
but those prices do not narrow the rights granted by the AGPL-covered source.

## Can I offer OpenCompany as a hosted service?

Yes. OpenCompany is choosing genuine open source rather than reserving competing hosting rights. If
you modify the covered Program and users interact with that modified version over a network, AGPL
section 13 requires you to offer those users the Corresponding Source of that version through the
network interaction. Conveying copies or combined works also invokes the applicable AGPL source,
notice, and copyleft requirements.

Whether a particular deployment, plugin, linked module, or combination forms one covered work is a
legal question. Obtain qualified counsel for a specific architecture.

## Can I white-label, embed, or redistribute OpenCompany?

The copyright license does not prohibit white-label, OEM, embedded, competing, or commercial use.
You must satisfy AGPL obligations for covered and combined works and preserve required notices. The
AGPL does not grant a general right to use the OpenCompany name, logo, or official-service identity;
see the [Trademark and Compatibility Policy](TRADEMARKS.md).

A fork or hosted service should use its own primary brand and may accurately state that it is based
on or compatible with OpenCompany.

## Must I publish all of my surrounding application code?

Not automatically merely because it communicates with OpenCompany over a documented protocol.
Independent services, clients, and integrations can remain separate works. Code that modifies,
copies, embeds, or links with AGPL-covered implementation may have different obligations.

OpenCompany will make reusable protocols, schemas, SDKs, integration/provider kits, examples, and
templates available under Apache-2.0 where their path notices explicitly say so. That permissive
boundary is designed for independent applications and for the shared OpenCompany/Bowerbird
integration ecosystem.

### Current Apache-2.0 path notices

A path is Apache-2.0 only if it carries its own notice. In this repository today:

| Path | Contents | Notice |
|---|---|---|
| `apps/avok/code-docs/` | Code Mode guides and examples for the `opencompany-code-v1` Ruby profile | [`apps/avok/code-docs/LICENSE`](apps/avok/code-docs/LICENSE) |

The Apache-2.0 text is in [`LICENSES/Apache-2.0.txt`](LICENSES/Apache-2.0.txt).

### Third-party files under the MIT license

These agent skills are copied unchanged from the official
[Laravel for Rust starter](https://github.com/laravel/rust), copyright Laravel Holdings Inc. Their
license text is in [`LICENSES/MIT-laravel.txt`](LICENSES/MIT-laravel.txt):

`auth-and-authorization`, `database-and-models`, `queues-and-workflows`,
`testing-laravel-rust-apps`, `upgrading-laravel-rust`, `validation-and-input` and
`writing-laravel-rust-apps`, all under `.agents/skills/`.

### Planned under Apache-2.0

Not published yet:

- **`opencompany-cli`**, a separate repository for the Rust `oc` CLI: terminal client and connected-host daemon, using
  only the public versioned API and realtime stream ([design](docs/planning/oc-cli-and-hosts.md)).
- **The `.ocarchive` workspace archive format specification** (Product Direction pillar 11,
  [data sovereignty](docs/planning/data-sovereignty.md)). It will be published under Apache-2.0 so anyone
  can read, write or migrate archives without OpenCompany code. The exporter and importer in this repository will be
  AGPL-3.0-only.
- **Protocol and schema packages and SDKs.** They will carry their own notices.

The former `integrations` package repository is archived read-only and keeps
the terms in its own notices; OpenCompany no longer depends on it.

## What remains proprietary?

OpenCompany Cloud operations, billing, metering, abuse prevention, hosted-fleet automation, and
company-internal systems may remain proprietary when they are separate works across documented
interfaces. The private Cloud cannot silently patch or copy the AGPL application into a private
fork or use a feature flag, license key, detached notice, or repository name to remove rights from
AGPL-covered files.

The accepted default is a complete open-source self-hosted application, not a crippled community
edition. There is no generic proprietary enterprise notice overriding the root license.

## What happened to prior BSL and FSL versions?

Nothing changes retroactively:

- versions published under Business Source License 1.1 retain their shipped Additional Use Grant,
  Change Date, and GPL future license;
- any version actually published under FSL-1.1-ALv2 retains its FSL terms and Apache future-license
  grant; and
- AGPL-3.0-only applies only to a version distributed with the reviewed AGPL license and notices.

Git history and release artifacts must preserve these distinctions. The current branch's earlier
FSL preparation was not itself proof that an FSL release was published.

## How are contributions licensed?

The community default is inbound equals outbound. Contributors retain copyright and certify origin
and authority with the [Developer Certificate of Origin 1.1](https://developercertificate.org/) and
a Signed-off-by line. Contributions to AGPL paths are accepted under AGPL-3.0-only; contributions to
explicit Apache-2.0 paths are accepted under Apache-2.0.

OpenCompany is not using a broad copyright-assignment CLA or implied proprietary relicensing grant.
See [CONTRIBUTING.md](CONTRIBUTING.md).

## References

- [GNU Affero General Public License v3](https://www.gnu.org/licenses/agpl-3.0.html)
- [OSI AGPL-3.0 approval](https://opensource.org/license/agpl-3-0)
- [Apache License 2.0](https://www.apache.org/licenses/LICENSE-2.0)
- [Open Source Definition](https://opensource.org/osd)
- [Developer Certificate of Origin 1.1](https://developercertificate.org/)

Historical license references:

- [Business Source License 1.1](https://mariadb.com/bsl11/)
- [FSL-1.1-ALv2](https://github.com/getsentry/fsl.software/blob/main/FSL-1.1-ALv2.template.md)

## Who should I contact?

For official Cloud, support, migration, certification, partnerships, trademark permission, or a
specific commercial arrangement, contact:

- enterprise@opencompany.app

This FAQ is product guidance, not legal advice.
