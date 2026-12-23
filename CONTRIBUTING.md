# Contributing to OpenCompany

Issues, design discussions, reproducible bug reports, documentation, integrations, and pull
requests are welcome. OpenCompany uses an inbound-equals-outbound model:

- contributions to AGPL-covered application paths are provided under `AGPL-3.0-only`;
- contributions to explicitly Apache-2.0 protocols, schemas, SDKs, integration kits, examples, and
  templates are provided under Apache-2.0; and
- documentation contributions use the license declared for that documentation path.

Contributors retain their copyright. The project does not infer copyright assignment, a private
relicensing grant, or permission to issue proprietary exceptions from a pull request.

## Developer Certificate of Origin

Every commit intended for merge must certify the
[Developer Certificate of Origin 1.1](https://developercertificate.org/) with a Signed-off-by line:

```text
Signed-off-by: Your Name <you@example.com>
```

Use `git commit -s` to add it. Signing off means you have the right to submit the contribution under
the destination's stated license; it is not a copyright assignment.

## Provenance and AI-assisted work

Submit only original work or material whose permission, source, and license are documented and
compatible. Disclose material AI assistance when it affects provenance review. Do not submit:

- credentials, auth state, customer data, private prompts or transcripts, or production logs;
- generated material whose rights or source cannot be explained;
- copied third-party code, tests, assets, datasets, or model output without compatible terms and
  attribution; or
- code that moves a proprietary Cloud implementation into an open-source path or AGPL core code
  into an Apache-only artifact.

Reviewers must verify destination license, third-party notices, test evidence, security impact, and
the Signed-off-by chain before merge. No automated check does this yet.

See [Licensing FAQ](LICENSING.md), [Commercial Use](COMMERCIAL_USE.md), and [Trademark and
Compatibility Policy](TRADEMARKS.md). This policy is not legal advice.

## Where to start

- [Current state](docs/CURRENT_STATE.md) says what exists, and the [Roadmap](docs/ROADMAP.md) what comes next.
- Read the [Product direction](docs/PRODUCT_DIRECTION.md) before you propose a feature. It is decided. Start with an issue,
  not a pull request, when your idea goes against it.
- The [README](README.md#development) explains how to run the application, and the
  [testing guide](docs/guides/testing.md) how to test it.
- [AGENTS.md](AGENTS.md) holds the rules for code, comments, workspace scoping and routing.

## Rules that follow from the direction

- **API first.** The web client in `clients/web` uses only the versioned `/api/v1` and the realtime stream, and so will
  every other client. What the UI needs must be in the OpenAPI contract. No server-rendered pages and no private endpoints.
  See the [API conventions](docs/architecture/api-v1-conventions.md).
- **A fixed set of objects.** No new object kinds, generic pages or nested containers. New product areas are add-on apps
  built from the existing objects, without storage of their own.
- **No integration packages per app.** A few deep connectors live in the application. Everything else goes through MCP
  servers, API manifests, skills and webhooks. See
  [Connections, events and routines](docs/planning/connections-events-routines.md).
- **Routines, not flows.** There is no visual flow builder, and a trigger is never consent.
- **One policy engine.** Make an action reversible, so it needs no approval. Gate what leaves the workspace, costs money or
  widens access. An agent never does more than the person it acts for. See the
  [governance model](docs/architecture/governance-model.md).
- **Computers are optional.** A feature must work for agents without one, and company data reaches a computer only through
  the virtual file system.
- **One scripting language.** Code Mode runs Ruby on mruby only.
- **Correct docs.** Describe what exists in [Current state](docs/CURRENT_STATE.md) and `docs/architecture/`, and what is
  planned in `docs/planning/`. Add a new document to [the index](docs/INDEX.md).
