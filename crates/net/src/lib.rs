//! # `net`: the one SSRF-safe HTTP client
//!
//! Every outbound HTTP request OpenCompany makes on behalf of a user, a workspace, an agent
//! or a connector (MCP servers, OAuth discovery and token exchange, web fetch, deep
//! connectors) goes through [`SafeClient`]. It replaces the PHP `McpUrlPolicy`,
//! `WebRequestGuard` and the pinned-address plumbing in `McpClient` with one implementation
//! of the same rules.
//!
//! ```
//! use net::{NetPolicy, RedirectPolicy, SafeClient};
//!
//! # async fn example() -> Result<(), net::Error> {
//! let mut policy = NetPolicy::new();
//! policy
//!     // Operator-approved private hosts (the `mcp.allowed_private_hosts` configuration).
//!     .allow_private_hosts(["mcp.internal", "10.20.0.0/16"])?
//!     .redirects(RedirectPolicy::revalidate(3));
//! let client = SafeClient::new(policy)?;
//!
//! // Refused before anything is sent: a literal that is not globally routable.
//! assert!(client.get("http://169.254.169.254/latest/meta-data/").is_err());
//!
//! let page = client
//!     .get("https://example.com/")?
//!     .fetch_bytes(1024 * 1024)
//!     .await?;
//! # let _ = page;
//! # Ok(())
//! # }
//! ```
//!
//! ## Threat model
//!
//! The attacker chooses a URL, or controls a server that an honest URL points at. A
//! workspace member registers an MCP server at `http://169.254.169.254/latest/meta-data/`;
//! an agent is lured into fetching `http://localhost:8080/admin`; a public endpoint answers
//! with `Location: http://10.0.0.5/`. The goal is always the same: make the application
//! server issue the request from *its* network position, where internal services, cloud
//! metadata and the application's own loopback listeners are reachable. That is server-side
//! request forgery (SSRF).
//!
//! The policy is a chain of independent checks. Each closes one bypass, and each would hold
//! on its own, so a bug in one does not open the others:
//!
//! 1. **URL rules** ([`NetPolicy::check_url`]) run before a request is sent, and again on
//!    every redirect hop: only `http` and `https`, no embedded credentials, the port on the
//!    allowlist (80 and 443 by default), and no `localhost` or cloud-metadata host names.
//! 2. **IP literals are classified before sending.** The HTTP connector does not consult a
//!    resolver when the host is already an IP address, so `http://127.0.0.1/` and
//!    `http://[::ffff:127.0.0.1]/` would skip the DNS filter entirely. [`classify`] refuses
//!    them here. The URL parser has already folded the shorthand spellings by then:
//!    `http://2130706433/`, `http://0x7f.1/` and `http://127.1/` all arrive as `127.0.0.1`.
//! 3. **DNS answers are filtered at connect time.** The resolver returns only the addresses
//!    the policy permits, and when it has none left the connection fails. See "DNS
//!    re-binding" below.
//! 4. **Redirects** are not followed by default. With [`RedirectPolicy::Revalidate`] every
//!    hop is checked against the same URL rules, and its host is resolved through the same
//!    resolver.
//! 5. **No proxy, ever.** See "Proxies" below.
//! 6. **IPv6 spellings of IPv4 addresses** (`::ffff:a.b.c.d`, the NAT64 prefix `64:ff9b::`,
//!    6to4, Teredo) take the class of the address they carry or are refused outright; and
//!    IPv6 is default-deny outside the global-unicast block. See [`addr`].
//! 7. **Response size** is capped while the body streams ([`RequestBuilder::fetch_bytes`]),
//!    so a hostile or broken server cannot exhaust memory.
//! 8. **Errors never contain a URL.** They name a host, a port, an address and a reason:
//!    nothing that could carry a credential, a signature or a token.
//!
//! ## DNS re-binding
//!
//! The classic guard resolves a name, checks the addresses, and then lets the HTTP stack
//! resolve the *same name again* when it connects. An attacker with a short-TTL record
//! answers the first lookup with a public address and the second with `127.0.0.1`. The
//! window between "checked" and "connected" is the vulnerability.
//!
//! This crate has no such window because it has no separate check: the resolver the HTTP
//! connector calls is the filter ([`resolve::SafeResolver`]). The connector asks it
//! immediately before dialling and dials exactly the addresses it returns. The resolver
//! removes every address the policy refuses and fails when nothing remains, so the connector
//! has nothing to dial. Whichever answer a re-binding attack switches to, that answer is
//! what gets filtered.
//!
//! A connection that is already established can be reused for later requests to the same
//! origin without a new lookup. That is safe: the peer at the other end is the address that
//! was permitted when the connection opened, and a later DNS change cannot move it.
//!
//! ## Proxies
//!
//! With a proxy, the resolver would see the proxy's address, not the target's, and the
//! proxy would then connect to the target from wherever the proxy runs: the resolver filter
//! would never see the real destination. Every client built here therefore calls
//! `no_proxy()`, which switches off every proxy source reqwest has, including the ones it
//! would otherwise read from the environment. This crate does not enable reqwest's
//! `system-proxy` feature itself either.
//!
//! ## Redirects
//!
//! A public URL that answers `Location: http://169.254.169.254/` is the cheapest SSRF there
//! is, so by default redirects are not followed and the 3xx response is returned to the
//! caller. Where following is needed (web fetch), [`RedirectPolicy::Revalidate`] applies the
//! full URL check to every hop before it is requested, bounds the chain, and resolves each
//! new host through the same filtering resolver, because the hop is an ordinary request on
//! the same client.
//!
//! ## The operator allowlist
//!
//! By default nothing but globally routable addresses is reachable. A self-hoster who runs
//! MCP servers or connectors on a private network opts in with exact host names and
//! networks ([`Allowlist`]). It is an operator control, read from environment or file
//! configuration at start-up; nothing a workspace admin, an agent or a routine can write
//! widens it. It can open loopback, RFC 1918, CGNAT and IPv6 unique-local addresses, which
//! are where an operator's own services live, and nothing else: link-local (where every
//! cloud metadata service lives), documentation, benchmarking, multicast and reserved ranges
//! stay blocked no matter what the list says.
//!
//! ## Three doors
//!
//! [`SafeClient::request`] returns this crate's [`RequestBuilder`]. Its `send` methods
//! check the URL a second time and return this crate's [`Error`]: the intended door.
//! [`SafeClient::execute`] sends a `reqwest::Request` built anywhere, after the same check.
//! [`SafeClient::reqwest_client`] is the door with the gap described below.
//!
//! ## The raw `reqwest::Client`
//!
//! `rmcp`, `oauth2` and `crates/ai` want a `reqwest::Client`, so [`SafeClient::reqwest_client`]
//! hands them the one this crate built. On that door the DNS filter, the redirect policy, the
//! absence of a proxy and the timeouts all still apply, but the IP-literal check does not:
//! reqwest exposes no hook that sees a request before it is sent, and the connector does not
//! ask a resolver about a literal host. Callers on that door run [`NetPolicy::check_url`] on
//! every URL themselves (which is all [`SafeClient::request`] adds), and use
//! [`policy_denial`] to tell a policy refusal from a network failure.
//!
//! ## What this crate does not do
//!
//! It does not decide which hosts are *allowed* for a workspace (the web access policy), it
//! does not size-limit bodies read by a library that owns the request, and it does not
//! provide a transport other than HTTP.

#![warn(missing_docs)]

pub mod addr;
pub mod client;
pub mod error;
pub mod policy;
pub mod resolve;

pub use addr::{AddressClass, classify, is_global};
pub use client::{CappedBody, CappedResponse, Fetched, RequestBuilder, SafeClient, policy_denial};
pub use error::{ConfigError, DeniedAddress, Error, Reason, TransportError, TransportKind};
pub use policy::{Allowlist, AllowlistEntry, MAX_URL_LEN, NetPolicy, PortPolicy, RedirectPolicy};
pub use resolve::{
    HickoryLookup, Lookup, LookupFuture, ResolveFailure, SafeResolver, StaticLookup,
};

// Re-exported so callers do not need a direct `reqwest` dependency for the types the client
// hands out. The workspace pins one `reqwest` (0.13); this is that one.
pub use reqwest::{Method, StatusCode, Url};
