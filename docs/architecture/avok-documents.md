# Avok documents

The Docs domain is the Rust entry point shared by the versioned API, agent tools and the `/docs` VFS adapter. Callers use `Documents::for_agent` with an authorized workspace scope, the runtime agent ID and the optional represented human. Construct the service for each operation so it resolves current identities and folder grants. The runtime still applies tool governance before calling the domain.

The domain loads the document and its ancestry within the workspace. The authorization engine checks folder denies and grants for agents, inherited document sharing for every actor, and the represented human's authorization when supplied. System files are written through the identity or memory APIs. A folder move or trash command checks the affected descendants where required. A subtree trash is atomic. Restore returns only entries in the selected trash batch, and the original parent must be writable and active.

## Mutations and versions

- `create(Create)` creates a document or folder at an authorized destination.
- `edit(id, Edit, base)` changes metadata or guarded content. Use `move_to(id, parent)` for a metadata-only move.
- `trash(id)` and `restore(id)` perform reversible changes. `purge(id)` is a separate human operation available for immediate purge under the Personal preset. Team and Company need the shared approval executor before they can purge. The Docs OpenAPI area currently exposes trash and restore.
- `read(id)` and `version_token(&document)` give an adapter the same opaque content token that the HTTP ETag carries. Pass the untouched token to `edit` or `restore_version`. Both compare under the mutation lock. A `Save::Conflict` contains the current authorized document and indicates whether the caller supplied a token. The HTTP adapter maps stale and missing preconditions to `412` and `428` respectively. A VFS caller can map the same result to its version-conflict response.

A snapshot retains the exact title, content and format. The web editor currently saves HTML and agent and VFS callers commonly write Markdown. The work-apps design still needs to decide the canonical editing format and conversion boundaries. The domain preserves both formats and the current API contract.

## Files, events and indexing

New uploads are workspace Files records with private Docs placements. The Files browser and ordinary download paths must exclude `document_attachment_only` records. A Docs download rechecks the placement and, for a signed grant, the issuer's current visibility. PHP attachments remain readable from their original scoped key. Removing their placements moves their backing bytes into the Files trash lifecycle.

Document events are appended in the same transaction as the mutation, with IDs in the internal payload. The realtime contract currently declares no Docs topic. Any future document topic needs live document-aware routing before it can expose these events to subscribers.

`Documents::search` takes ranked document IDs from a workspace semantic index when available, filters them through the current document policy and falls back to literal title and body search. The HTTP adapter uses fallback search until the Avok memory application supplies ranked hits. The memory application can consume the internal mutation events to schedule indexing and invalidate stale hits.
