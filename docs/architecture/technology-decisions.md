# Technology decisions

The current stack. See [Product Direction](../PRODUCT_DIRECTION.md) for product commitments and
[Current State](../CURRENT_STATE.md) for what is built.

| Component | Choice | Ownership |
|---|---|---|
| Application backend | Avok on Laravel for Rust, pinned to an exact version in `Cargo.toml` | `apps/avok` owns application composition, HTTP adapters and domain services. Framework-free libraries live under `crates/`. |
| Browser | Vue 3, Vue Router, Reka UI, Vite and TanStack Query | The SPA in `clients/web` owns navigation and browser UI and uses types generated from OpenAPI. |
| Desktop (planned) | Native Rune app on a shared Rust client core | Not built yet. The core has no UI code. See [Native clients](../planning/native-client.md). |
| Public interfaces | Spec-first `/api/v1` and the OpenCompany workspace stream over WebSocket/SSE | Avok owns session and workspace authorization. Desktop, mobile and `oc` use the versioned contracts. |
| Model execution | App-owned runtime and `crates/ai` | Avok governs the tool loop, credentials, memory, prompt context and usage. The framework-free crate owns provider catalog data and normalized model protocols. |
| Storage and memory | PostgreSQL, pgvector, PostgreSQL full-text search and scoped repositories | Workspace rows and event history live in PostgreSQL. Files use installation-owned storage. |
| Background work | Laravel for Rust queue workers and scheduler | The app owns run leases, reconciliation, idempotency and policy. |
| Realtime | OpenCompany stream and workspace event log | Durable subscriptions replay authorized events by cursor. Typing, presence and reply previews are ephemeral. |
| Agent tools | App-owned VFS, guarded MCP client and mruby Code Mode | The VFS is the governed path to company data. The pinned mruby engine runs as a sandboxed guest. The MCP client library is framework-free; the app owns its approvals and credentials. |
| External connections | App-owned connectors and a guarded MCP client | API manifests, skills and inbound webhooks are the other planned generic paths. There are no per-app integration packages. |
| Deployment | Avok image and PostgreSQL 18 with pgvector | Avok serves HTTP and the static SPA. The container launcher supervises the queue workers and scheduler. |
