# Artifacts and Forms

Status: accepted design. Artifacts and forms do not exist in the application yet. The
[render crate](../../crates/render/README.md) already makes PDFs, spreadsheets, Word files and charts. The binding
summary is in the [Product Direction](../PRODUCT_DIRECTION.md), pillar 7.

An artifact is something an agent builds for people to look at or use: a report, a dashboard, a small tool. What sets
it apart here is that it runs on live, governed company data with approvals, audit and self-hosting, and not on a
copy of the data.

## Decisions

1. **Artifact is a core primitive,** and the only one that holds code. Every Space has an **Artifacts** tool.
2. **Two artifact kinds, one model:**
   - **Pages:** declarative reports and dashboards built from blocks.
   - **Interactive artifacts:** custom HTML UI plus optional mruby endpoints.
3. **Artifacts never own storage.** Data lives in Tables and other primitives through bindings. An
   artifact that needs state gets an artifact-owned Table, which is visible and governed.
4. **One manifest family.** An app manifest is a package of record types, views, routines, an agent
   pack and artifacts. Interactive artifacts are how apps get custom views, so an artifact can
   graduate into an app.
5. **Forms: both, through one pipeline.**
   - **Form** is a first-class view type over any Table.
   - Artifacts may render custom form UIs, but must submit through the same form submission
     endpoint.
   - Conversational intake is a render mode of the same form.
6. **Runtime:**
   - Interactive UI runs in a sandboxed iframe on a separate user-content origin and speaks the
     **MCP Apps bridge** (`ui/*` over postMessage).
   - Server logic is **mruby endpoints**.
   - Agents with a computer may build with real frameworks and publish the **static build output**.
   - No generated JavaScript ever runs on the server.
7. **Private by default.** Publishing outside the workspace is `exposure_widening`, so it always
   needs approval. Public publishing is off per workspace until an admin enables it.

## Artifact model

### Kinds

| Kind | What it is | Code | Typical examples |
|---|---|---|---|
| **Page** (report or dashboard) | An ordered set of blocks: text, live view embeds (table, board, chart, KPI, timeline), query results, diagrams, images. Live, or snapshotted on a schedule | None | Weekly sales report, ops dashboard, board update, project status page |
| **Interactive** | An HTML UI (single file, or a static bundle from an agent's computer) plus optional mruby endpoints and bindings | HTML/JS in the sandbox; mruby on the server | Quote calculator, approval portal, inventory scanner, client portal, internal tool, custom form UI |

Pages cover most reports with no code at all, which keeps them safe, live and cheap. Interactive artifacts are for
what a Page cannot do.

### Built-in blocks

| Block | Implementation |
|---|---|
| Chart | Vega-Lite, rendered client-side |
| Diagram | Mermaid, rendered client-side |
| Document export | Typst to PDF on the server, stored in Files with permissions |
| Others | Markdown, KPI, table, board, timeline, query result, image, file |

Exports become Files, with the permissions of Files.

### Manifest (one family with apps)

An artifact manifest declares:

- **Identity:** slug, kind, title, owner (a human sponsor plus the authoring agent) and Space.
- **Bindings:** named requirements, for example `LEADS: table, read+create`. They resolve to concrete
  workspace resources at install or creation time. Requested operations are a ceiling, not a grant.
- **Endpoints:**

  | Field | Values |
  |---|---|
  | Script | An mruby script |
  | Method | HTTP method |
  | Auth | `viewer` (workspace member), `share` (signed link) or `public` |
  | Side effect | `read`, `internal_write` or `external` |
  | Schemas | Request and response JSON schema |
  | Limits | Rate limit, cache TTL |

- **UI:** a `ui/` entry (HTML) and its CSP needs: connect, resource and frame domains, default deny.
- **Runtime AI:** allowed or not, with a per-artifact quota.
- **Publishing:** the allowed publishing levels.

Agents find endpoints through one typed, permission-filtered **catalog** (`list_`, `describe_` and
`run_artifact_endpoint`), not through a tool per endpoint. **Templates** copy source, tests, assets and requirements,
and never authority, data or history.

### Storage, versions and lifecycle

- **Storage.** Bundles are files in the single Files store, under an artifact-owned system area that
  is exposed in the VFS at `/artifacts/<slug>/`. Agents edit them like a small repository.
- **Change sets.** Edits go through **platform change sets**. Drafts are mutable. Publishing creates an **immutable
  version** at a **stable URL**. Restoring a version creates a new version.
- **Runs and events.** Endpoint calls and refreshes are runs, and every call is an event in the event
  log.
- **Lifecycle:**
  - Every artifact has an owner, a status (draft, current or archived), a last-viewed date and a
    last-data-touched date.
  - A stale sweep routine proposes archiving artifacts nobody uses.
  - Archiving removes the artifact from search and agent context and keeps its URL as a tombstone.
- **Remix.** Allowed within the workspace only. Remixing copies the source, never data or authority. Public remixing
  is how phishing pages spread on other platforms.

## Runtime and security

### UI sandbox

- **Separate origin.** Artifacts render in an iframe on a dedicated user-content origin, ideally one
  subdomain per artifact (`{hash}.{usercontent-domain}`), through a sandbox proxy on a different
  origin from the app. That origin never carries session cookies. Google recommends this pattern
  ([web.dev](https://web.dev/articles/securely-hosting-user-data)), and the MCP Apps specification
  requires it for web hosts
  ([MCP Apps spec 2026-01-26](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)).
- **Self-hosters** configure `ARTIFACT_ORIGIN`. If they can't provide a second hostname, OpenCompany
  falls back to a `CSP: sandbox` header with an opaque-origin iframe, and documents the reduced
  isolation in Admin.
- **Native clients** load the same origin in an embedded web engine, or open it in the browser, and
  relay the same bridge. Pages are drawn natively ([Native clients](native-client.md#content-and-artifacts)).
- **Default-deny CSP** comes from the manifest, plus `object-src 'none'` and no nested frames.
  Approved library presets (charts, maps, grid) are served from the user-content origin.
- **Bridge.** The MCP Apps `ui/*` bridge (`tools/call`, `ui/message`, `ui/update-model-context`).
  Only tools marked **app-visible** are callable. That set is the artifact's bound workspace
  operations, its endpoints, and the host AI bridge.
- **Untrusted messages.** Anything an artifact sends toward an agent (`ui/message`,
  `ui/update-model-context`) is tagged as untrusted content.

### Identity

| Viewer | Effective access |
|---|---|
| **Workspace member** | The artifact's bindings ∩ the viewer's own access (on-behalf-of, pillar 5). Mutations are recorded as "artifact X on behalf of Y" |
| **Share-link visitor** | Only endpoints and **published queries** marked share-safe. A published query is a field-allowlisted, read-only projection that the owner approves |
| **Public visitor** | An anonymous principal. It can use only public endpoints, published queries and form submission, all rate-limited. No AI and no connections unless an admin explicitly allows them for that artifact |

### Server logic (mruby endpoints)

- **Endpoint profile.** A new `endpoint` mruby profile: short wall clock (about 5–10 s),
  `ctx.request`, binding handles, a viewer principal, and a synchronous runner that still produces a
  run and an event.
- **Long work** is queued as a routine or event and runs asynchronously.
- **Writes** go through change sets. Reversible internal writes auto-apply per the governance
  preset. External actions follow normal approvals. Endpoints whose side effects need approval cannot
  run unattended.

### AI at runtime

The host AI bridge (`ai.complete`, `ai.extract`) is billed to the workspace budget with a quota per
artifact. It is off for public visitors by default.

### Built on a computer

Agents with a computer may use real frameworks (Vite, React, Svelte) and publish only the **static
build output** as artifact assets. Server logic stays in mruby endpoints. A long-running app server
on the agent's computer is a "preview" or development mode only, never the publishing path.
Cloudflare Dynamic Workers or edge isolates could later be an optional Cloud adapter, never a
self-host requirement.

## Publishing and governance

| Level | Who sees it | Gate (all presets unless noted) |
|---|---|---|
| Draft | Owner and authoring agent | None (reversible) |
| Space | Space members | Auto in Personal and Team (internal, reversible); per Space policy in Company |
| Workspace | All members | Same as Space |
| Signed link | Anyone holding the link (password and expiry optional) | `exposure_widening`: Personal asks, Team needs an admin, Company needs an admin plus a second approver |
| Public | Anyone; can be listed or unlisted | Same as signed link, **and** the workspace must have public publishing enabled (off by default) |

- **Escalations.** New write endpoints, new bindings or wider operations, new egress domains, enabling
  AI or connections for visitors, and custom domains are all approval-gated `exposure_widening`.
- **Unpublish keeps the data.** Republishing is allowed.
- **Published surfaces registry.** Admin gets one list of every artifact and form reachable from
  outside the workspace. It shows owner, level, last change, traffic and kill switch, and supports
  per-workspace and instance-level takedown.
- **Abuse controls for public surfaces:**
  - rate limits and captcha;
  - a "report" link;
  - password-type fields and brand-impersonation patterns blocked or approval-gated;
  - a pre-publish scan;
  - an instance-admin kill switch.

## Forms

### One pipeline

- **Form is a first-class view type** over any Table or app record type. Each submission is a
  record. That record is a change set by the `form visitor` principal and emits a `form.submitted`
  event. Routines, agents, approvals, the VFS and search then work with no extra code.
- **Artifacts can render fully custom form UIs**, but they must post to the same **form submission
  endpoint** (by form ID). Validation, spam protection, consent, retention, upload quarantine and
  audit therefore live in one place.
- **Not a separate app.** Every Table can have forms, and add-on apps use them too (a CRM lead form,
  a Recruiting application form, a Helpdesk ticket form). Forms appear in a Table's views and in the
  Space's Artifacts list, so everything published lives in one place.

### Form definition (JSON, agent-authorable)

- **Fields:** mapped to typed record fields. Text, long text, number, email, phone, URL, date, select,
  multi-select, checkbox, rating, file upload, signature, person, and relation via a lookup.
- **Structure and logic:** pages and sections; conditional show/hide and jumps; calculations.
- **Prefill and context:** hidden and prefilled fields from URL parameters, for example a campaign
  source or a record ID for update forms.
- **Validation and consent:** required fields, patterns and min/max; consent blocks with stored
  consent text and version.
- **Submission behavior:** partial-save policy; thank-you message, redirect, or "show the created
  record to the submitter".
- **Retention:** a retention and auto-delete policy.
- **Later:** payments.

Agents generate forms on request ("make an intake form for Leads with budget and timeline") as a
**plan, then preview, then approve** proposal. Humans edit forms in a builder in the client.

### Render modes (same definition)

1. **Page:** all questions on one page.
2. **One question at a time.**
3. **Conversational intake:** a public chat agent whose only tool is "submit to this form" (and read
   published FAQs). Its output is still validated by the form schema.
4. **Embed:** an iframe or JS popup on a customer's site.
5. **Internal:** members fill a form in the app or in Telegram (Mini App). This replaces ad-hoc
   request flows, for example "request a purchase" creates an Issue plus an approval.

### Submission pipeline

1. **Receive:** the public origin, which never carries auth cookies.
2. **Spam check:** captcha (ALTCHA by default, which is MIT-licensed, self-hosted and needs no
   third-party processor; Turnstile, hCaptcha and reCAPTCHA are pluggable), a honeypot, and
   per-IP and per-form throttles.
3. **Validate** against the schema.
4. **Quarantine uploads:** size caps, MIME sniffing, files served only as attachments, and an
   optional malware scan hook.
5. **Create the record** through a change set by the form-visitor principal, plus the
   `form.submitted` event.
6. **Untrusted by design:** the payload is tagged untrusted, so routines it triggers start without
   automatic approval for external actions.
7. **Notify and respond:** notifications, an optional confirmation email through Mail, and the
   thank-you or redirect.

**Data rights.** Submitters' data supports export and erasure, and retention jobs auto-delete it.

## Where artifacts show up in the UI

- **Sidebar.** Each Space's tools are **Issues, Tables, Docs, Files, Artifacts and Routines**.
  The Artifacts tool lists pages, interactive artifacts and the Space's forms.
- **Chat and context pane.** When an agent builds an artifact, the chat shows an artifact card. The
  artifact opens in the **context pane** with a live preview that refreshes as the agent edits the
  draft (split screen). "Publish" is a governed action on the card.
- **Make view.** Each person sees a list of finished outputs from their agents, separate from
  chat scrollback.
- **Admin.** The published surfaces registry.

## Portability: MCP Apps

The [MCP Apps](https://modelcontextprotocol.io/extensions/apps/overview.md) standard provides the bridge and the
packaging format. It has no persistence, publishing, versions or anonymous access; OpenCompany adds those.

Later (Phase 5), OpenCompany's MCP server exposes interactive artifacts as `ui://` resources. A
workspace's artifacts then render inside Claude or ChatGPT, using the user's own OpenCompany access.

## Phasing

| Phase | Artifacts and forms work |
|---|---|
| 0 | User-content origin and sandbox proxy design |
| 1 · Messenger | Pages (blocks, live views, charts, diagrams, snapshots); interactive artifacts at private, Space and workspace level with read bindings; artifact cards and live preview in the context pane; versions and stable URLs; `/artifacts` VFS mount |
| 2 · Computer | mruby `endpoint` profile and write bindings through change sets; AI bridge with quotas; static bundles built on agents' computers; **Forms v1** (form view, page mode, internal and public submission, captcha, uploads, `form.submitted` events) |
| 3 · Governance | Signed and public publishing with published queries; published surfaces registry, abuse controls and kill switch; lifecycle sweeps; **Forms v2** (logic, partial saves, one-question mode, conversational intake, embeds, consent and retention) |
| 4 · Work apps | Artifacts as custom views in app manifests; artifact-to-app packaging; templates |
| 5 · Cloud | Custom domains, MCP Apps export to Claude and ChatGPT, Git export, payments in forms and artifacts, optional edge-isolate adapter for Cloud |

## Open questions

- The default user-content domain scheme for Cloud, and documentation for self-hosters.
- Whether page snapshots are stored as Files (PDF or HTML) or as frozen query results.
- Payment provider for forms and artifacts (Stripe first?), and how it fits the `financial` action
  class.
- Custom-domain verification and TLS automation for self-hosters.
