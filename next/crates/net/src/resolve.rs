//! DNS resolution that cannot be used to reach a private address.
//!
//! The HTTP connector resolves a host name immediately before it dials, and dials exactly the
//! addresses the resolver returns. That is the property the whole design rests on: if the
//! resolver only ever returns addresses the policy permits, no check-then-connect gap exists
//! for a DNS re-binding attack to slip through (see the crate docs).
//!
//! Three pieces live here:
//!
//! * [`Lookup`]: "give me the addresses of this host". Production uses [`HickoryLookup`];
//!   tests and callers that want a different resolver (DNS over HTTPS, a pinned table) plug
//!   in their own.
//! * [`SafeResolver`]: the [`reqwest::dns::Resolve`] implementation installed in the client.
//!   It runs every answer through [`NetPolicy::permits_address`] and fails when nothing
//!   permitted remains.
//! * [`ResolveFailure`]: the marker error the resolver returns, which the client turns back
//!   into a typed [`Error`](crate::Error).

use std::error::Error as StdError;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;

use hickory_resolver::TokioResolver;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

use crate::AddressClass;
use crate::addr;
use crate::error::{TransportError, TransportKind};
use crate::policy::{NetPolicy, normalize_host};

/// The future returned by [`Lookup::lookup`].
pub type LookupFuture<'a> = Pin<Box<dyn Future<Output = io::Result<Vec<IpAddr>>> + Send + 'a>>;

/// Resolves a host name to its IP addresses, before the policy filters them.
///
/// Implementations return every address they found, including private and reserved ones;
/// filtering is not their job. A host with no address records is an error
/// ([`io::ErrorKind::NotFound`] when the distinction is known).
pub trait Lookup: Send + Sync {
    /// Looks `host` up. `host` is lower case, without a trailing dot, and is never an IP
    /// literal (those never reach a resolver).
    fn lookup<'a>(&'a self, host: &'a str) -> LookupFuture<'a>;
}

/// The production resolver: [hickory-resolver](https://github.com/hickory-dns/hickory-dns)
/// reading `/etc/resolv.conf` and the system hosts file.
///
/// It is app-owned on purpose. `reqwest`'s own `hickory-dns` option would still return
/// whatever the network answered; the filtering in [`SafeResolver`] needs to sit between the
/// two, which only a resolver this crate constructs allows.
pub struct HickoryLookup {
    resolver: TokioResolver,
}

impl HickoryLookup {
    /// Builds a resolver from the system configuration: the name servers and search domains
    /// in `/etc/resolv.conf` (the registry on Windows) and the system hosts file.
    ///
    /// Constructing it reads those files and opens no connection, so it may be called
    /// outside a Tokio runtime. Lookups need one.
    ///
    /// # Errors
    ///
    /// [`Error::Transport`](crate::Error::Transport) with [`TransportKind::Dns`] when the
    /// system configuration cannot be read or the resolver cannot be initialised.
    ///
    /// [`TransportKind::Dns`]: crate::TransportKind::Dns
    pub fn from_system_conf() -> Result<Self, crate::Error> {
        let resolver = TokioResolver::builder_tokio()
            .and_then(|builder| builder.build())
            .map_err(|error| TransportError::new(TransportKind::Dns, error.to_string()))?;
        Ok(Self { resolver })
    }

    /// Wraps a resolver built with explicit configuration (other name servers, DNS over
    /// TLS, a hosts file of the caller's choosing).
    pub fn new(resolver: TokioResolver) -> Self {
        Self { resolver }
    }
}

impl Lookup for HickoryLookup {
    fn lookup<'a>(&'a self, host: &'a str) -> LookupFuture<'a> {
        Box::pin(async move {
            // A and AAAA are queried together and CNAME chains followed by hickory; only the
            // final addresses are returned, which is all the filter needs.
            self.resolver
                .lookup_ip(host)
                .await
                .map(|lookup| lookup.into_iter().collect())
                .map_err(|error| {
                    let kind = if error.is_nx_domain() || error.is_no_records_found() {
                        io::ErrorKind::NotFound
                    } else {
                        io::ErrorKind::Other
                    };
                    io::Error::new(kind, error.to_string())
                })
        })
    }
}

impl std::fmt::Debug for HickoryLookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HickoryLookup")
    }
}

/// A [`Lookup`] with a fixed table: no network, no DNS.
///
/// For tests in this crate and in the crates that build on it (a test can make a public-looking
/// host name resolve to `127.0.0.1` and assert that the client refuses it), and for pinning a
/// host to known addresses. Names it does not know have no address records.
#[derive(Debug, Clone, Default)]
pub struct StaticLookup {
    table: Vec<(String, Vec<IpAddr>)>,
}

impl StaticLookup {
    /// An empty table: every host has no address records.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Maps `host` (any case, trailing dot or not) to `addresses`. A later call for the same
    /// host replaces the earlier one.
    pub fn with_host(mut self, host: &str, addresses: impl IntoIterator<Item = IpAddr>) -> Self {
        let host = normalize_host(host);
        self.table.retain(|(name, _)| name != &host);
        self.table.push((host, addresses.into_iter().collect()));
        self
    }
}

impl Lookup for StaticLookup {
    fn lookup<'a>(&'a self, host: &'a str) -> LookupFuture<'a> {
        let result = self
            .table
            .iter()
            .find(|(name, _)| name == host)
            .map(|(_, addresses)| addresses.clone())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no address records"));
        Box::pin(std::future::ready(result))
    }
}

/// Why the resolver returned no address.
///
/// It is carried inside a `reqwest::Error` for callers that use the raw
/// [`reqwest::Client`](crate::SafeClient::reqwest_client); [`policy_denial`](crate::policy_denial)
/// lifts it back out.
#[derive(Debug, thiserror::Error)]
pub enum ResolveFailure {
    /// DNS answered, and the policy refused every address. Not a lookup failure: the host
    /// exists and points somewhere the client must not go.
    #[error("blocked {class} address {ip} for host {host}")]
    Blocked {
        /// The host that was being resolved.
        host: String,
        /// The first refused address, in canonical form.
        ip: IpAddr,
        /// Why it was refused.
        class: AddressClass,
    },

    /// DNS answered that the host has no address records (NODATA), or returned none.
    #[error("host {host} has no address records")]
    NoAddress {
        /// The host that was being resolved.
        host: String,
    },

    /// The lookup itself failed (name not found, resolver unreachable, timeout).
    #[error("DNS lookup for {host} failed: {source}")]
    Lookup {
        /// The host that was being resolved.
        host: String,
        /// The underlying failure.
        #[source]
        source: io::Error,
    },
}

impl ResolveFailure {
    /// The host that was being resolved.
    pub fn host(&self) -> &str {
        match self {
            ResolveFailure::Blocked { host, .. }
            | ResolveFailure::NoAddress { host }
            | ResolveFailure::Lookup { host, .. } => host,
        }
    }
}

/// The resolver installed in every client this crate builds.
///
/// It answers with the permitted subset of the lookup's result: globally routable addresses,
/// plus private ones the operator allowlist covers for that host. When the subset is empty
/// the resolution fails, so the connector has nothing to dial. Each address is returned in
/// canonical form with port `0`; the connector fills in the URL's port.
pub struct SafeResolver {
    policy: Arc<NetPolicy>,
    lookup: Arc<dyn Lookup>,
}

impl SafeResolver {
    /// Builds a resolver that filters `lookup`'s answers with `policy`.
    pub fn new(policy: Arc<NetPolicy>, lookup: Arc<dyn Lookup>) -> Self {
        Self { policy, lookup }
    }

    /// The policy every answer is checked against.
    pub fn policy(&self) -> &NetPolicy {
        &self.policy
    }
}

impl Resolve for SafeResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let policy = Arc::clone(&self.policy);
        let lookup = Arc::clone(&self.lookup);
        Box::pin(async move {
            let host = normalize_host(name.as_str());

            // hyper-util never passes an IP literal to a resolver, but the filter is the one
            // thing that must not depend on that staying true.
            let addresses = match host.parse::<IpAddr>() {
                Ok(literal) => vec![literal],
                Err(_) => match lookup.lookup(&host).await {
                    Ok(addresses) => addresses,
                    // Invariant: lookups that fail, answer nothing, and answer only blocked
                    // addresses stay distinct. The first two are transport failures; the last
                    // is a policy refusal and must surface as one.
                    Err(source) => {
                        let failure: Box<dyn StdError + Send + Sync> =
                            Box::new(ResolveFailure::Lookup { host, source });
                        return Err(failure);
                    }
                },
            };

            let mut permitted = Vec::with_capacity(addresses.len());
            let mut first_refused = None;
            for address in addresses {
                if policy.permits_address(&host, address) {
                    permitted.push(SocketAddr::new(addr::canonical(address), 0));
                } else if first_refused.is_none() {
                    first_refused = Some(address);
                }
            }

            if !permitted.is_empty() {
                let addrs: Addrs = Box::new(permitted.into_iter());
                return Ok(addrs);
            }

            let failure: Box<dyn StdError + Send + Sync> = Box::new(match first_refused {
                Some(address) => ResolveFailure::Blocked {
                    host,
                    ip: addr::canonical(address),
                    class: addr::classify(address),
                },
                None => ResolveFailure::NoAddress { host },
            });
            Err(failure)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn name(host: &str) -> Name {
        Name::from_str(host).expect("test names are well formed")
    }

    fn ips(texts: &[&str]) -> Vec<IpAddr> {
        texts
            .iter()
            .map(|text| IpAddr::from_str(text).expect("test addresses are well formed"))
            .collect()
    }

    /// Runs one resolution and returns the addresses (with their port) or the failure.
    async fn resolve(
        policy: &NetPolicy,
        lookup: StaticLookup,
        host: &str,
    ) -> Result<Vec<String>, ResolveFailure> {
        let resolver = SafeResolver::new(Arc::new(policy.clone()), Arc::new(lookup));
        match resolver.resolve(name(host)).await {
            Ok(addrs) => Ok(addrs.map(|addr| addr.to_string()).collect()),
            Err(error) => Err(*error
                .downcast::<ResolveFailure>()
                .expect("resolver failures carry a ResolveFailure")),
        }
    }

    /// The refusal a blocked resolution ended in: host, address, class.
    fn refusal(result: Result<Vec<String>, ResolveFailure>) -> (String, IpAddr, AddressClass) {
        match result {
            Err(ResolveFailure::Blocked { host, ip, class }) => (host, ip, class),
            other => panic!("expected a blocked resolution, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn only_permitted_addresses_are_returned() {
        // A public address among private ones: the public one is dialled, the others dropped.
        let lookup = StaticLookup::empty()
            .with_host(
                "Mixed.Example.",
                ips(&["10.0.0.1", "8.8.8.8", "2606:4700::1111", "::ffff:10.0.0.2"]),
            )
            .with_host("public.example", ips(&["1.1.1.1"]));
        let resolved = resolve(&NetPolicy::new(), lookup, "mixed.example").await;
        assert_eq!(
            resolved.unwrap(),
            ["8.8.8.8:0".to_owned(), "[2606:4700::1111]:0".to_owned()]
        );
    }

    #[tokio::test]
    async fn a_host_with_only_private_answers_is_blocked() {
        let lookup = StaticLookup::empty().with_host("rebind.example", ips(&["127.0.0.1"]));
        let failure = resolve(&NetPolicy::new(), lookup, "rebind.example").await;
        assert_eq!(
            refusal(failure),
            (
                "rebind.example".to_owned(),
                ips(&["127.0.0.1"])[0],
                AddressClass::Private
            )
        );
    }

    #[tokio::test]
    async fn forbidden_addresses_are_blocked_even_for_allowlisted_hosts() {
        let mut policy = NetPolicy::new();
        policy
            .allow_private_hosts(["meta.example", "0.0.0.0/0", "::/0"])
            .unwrap();
        let lookup = StaticLookup::empty().with_host("meta.example", ips(&["169.254.169.254"]));
        let failure = resolve(&policy, lookup, "meta.example").await;
        assert_eq!(
            refusal(failure),
            (
                "meta.example".to_owned(),
                ips(&["169.254.169.254"])[0],
                AddressClass::Forbidden,
            )
        );
    }

    #[tokio::test]
    async fn allowlisted_hosts_and_networks_open_private_answers() {
        let lookup = StaticLookup::empty()
            .with_host("by-host.example", ips(&["10.0.0.5", "127.0.0.1"]))
            .with_host("by-network.example", ips(&["10.20.0.5"]))
            .with_host("other.example", ips(&["10.21.0.5"]));
        let mut policy = NetPolicy::new();
        policy
            .allow_private_hosts(["by-host.example", "10.20.0.0/16"])
            .unwrap();
        assert_eq!(
            resolve(&policy, lookup.clone(), "by-host.example")
                .await
                .unwrap(),
            ["10.0.0.5:0".to_owned(), "127.0.0.1:0".to_owned()]
        );
        assert_eq!(
            resolve(&policy, lookup.clone(), "by-network.example")
                .await
                .unwrap(),
            ["10.20.0.5:0".to_owned()]
        );
        let (host, ip, class) = refusal(resolve(&policy, lookup, "other.example").await);
        assert_eq!(
            (host.as_str(), ip, class),
            (
                "other.example",
                ips(&["10.21.0.5"])[0],
                AddressClass::Private
            )
        );
    }

    #[tokio::test]
    async fn no_answer_and_failed_lookups_stay_distinct_from_a_policy_refusal() {
        let policy = NetPolicy::new();
        let lookup = StaticLookup::empty().with_host("empty.example", Vec::new());
        match resolve(&policy, lookup.clone(), "empty.example").await {
            Err(ResolveFailure::NoAddress { host }) => assert_eq!(host, "empty.example"),
            other => panic!("expected an empty answer, got {other:?}"),
        }
        match resolve(&policy, lookup, "unknown.example").await {
            Err(ResolveFailure::Lookup { host, source }) => {
                assert_eq!(host, "unknown.example");
                assert_eq!(source.kind(), io::ErrorKind::NotFound);
            }
            other => panic!("expected a lookup failure, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn mapped_addresses_are_returned_as_ipv4() {
        let lookup = StaticLookup::empty().with_host("mapped.example", ips(&["::ffff:8.8.8.8"]));
        assert_eq!(
            resolve(&NetPolicy::new(), lookup, "mapped.example")
                .await
                .unwrap(),
            ["8.8.8.8:0".to_owned()]
        );
    }

    #[tokio::test]
    async fn the_resolver_can_be_asked_about_a_literal() {
        // Not a path hyper-util takes, but it must be safe if it ever did.
        let policy = NetPolicy::new();
        let resolved = resolve(&policy, StaticLookup::empty(), "10.0.0.1").await;
        assert!(matches!(resolved, Err(ResolveFailure::Blocked { .. })));
        let resolved = resolve(&policy, StaticLookup::empty(), "8.8.8.8").await;
        assert_eq!(resolved.unwrap(), ["8.8.8.8:0".to_owned()]);
    }

    #[tokio::test]
    async fn static_lookup_normalises_names_and_replaces_entries() {
        let lookup = StaticLookup::empty()
            .with_host("A.Example.", ips(&["10.0.0.1"]))
            .with_host("a.example", ips(&["10.0.0.2"]));
        assert_eq!(lookup.table.len(), 1);
        let known = lookup.lookup("a.example").await;
        assert_eq!(known.unwrap(), ips(&["10.0.0.2"]));
        let unknown = lookup.lookup("b.example").await;
        assert_eq!(unknown.unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn failure_reports_its_host() {
        let failure = ResolveFailure::NoAddress {
            host: "a.example".to_owned(),
        };
        assert_eq!(failure.host(), "a.example");
        assert_eq!(failure.to_string(), "host a.example has no address records");
    }

    #[test]
    fn the_system_resolver_can_be_constructed_without_a_runtime() {
        // Reads /etc/resolv.conf and the hosts file; opens nothing and needs no runtime.
        let lookup = HickoryLookup::from_system_conf()
            .expect("the system resolver configuration is readable");
        assert_eq!(format!("{lookup:?}"), "HickoryLookup");
    }
}
