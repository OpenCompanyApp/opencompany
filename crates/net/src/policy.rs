//! The network policy: what the client is allowed to connect to.
//!
//! [`NetPolicy`] is a plain value the application builds once from operator configuration
//! (`mcp.allowed_private_hosts`, response limits, timeouts) and hands to
//! [`SafeClient::new`](crate::SafeClient::new). It holds no I/O and no secrets, so it can be
//! cloned freely, shown in diagnostics and compared in tests.
//!
//! It owns three things:
//!
//! * the URL rules that run before a request is sent and again on every redirect hop
//!   ([`NetPolicy::check_url`]);
//! * the operator allowlist of private hosts and networks, the only way a non-global address
//!   can ever be dialled ([`Allowlist`]);
//! * the limits every client built from the policy enforces (ports, redirects, timeouts).
//!
//! It does **not** own response-size limits: those are per call, because MCP (5 MiB) and web
//! fetch (10 MiB) differ, and a streaming consumer may want no limit at all on the stream it
//! inspects itself.

use std::collections::BTreeSet;
use std::fmt;
use std::net::IpAddr;
use std::time::Duration;

use ipnet::IpNet;
use url::{Host, Url};

use crate::addr::{self, AddressClass};
use crate::error::{ConfigError, DeniedAddress, Error, Reason};

/// Longest URL text the policy accepts. Matches the PHP guards this crate replaces; a longer
/// URL is refused before it is parsed or logged.
pub const MAX_URL_LEN: usize = 2048;

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_TOTAL_TIMEOUT: Duration = Duration::from_secs(30);

/// Host names that no allowlist entry can ever permit. They belong to cloud providers and
/// name their instance-metadata services.
const METADATA_HOSTS: [&str; 2] = ["metadata.google.internal", "metadata.goog"];

const LOCALHOST: &str = "localhost";
const LOCALHOST_SUFFIX: &str = ".localhost";

/// Which destination ports may be connected to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortPolicy {
    /// Only the listed ports (the scheme's default port when the URL names none).
    AllowList(BTreeSet<u16>),
    /// Any port.
    Any,
}

impl PortPolicy {
    /// The default: 80 and 443 only.
    pub fn http_and_https() -> Self {
        PortPolicy::AllowList(BTreeSet::from([80, 443]))
    }

    /// `true` when a connection to `port` is allowed.
    pub fn allows(&self, port: u16) -> bool {
        match self {
            PortPolicy::AllowList(ports) => ports.contains(&port),
            PortPolicy::Any => true,
        }
    }
}

impl Default for PortPolicy {
    fn default() -> Self {
        Self::http_and_https()
    }
}

/// How redirects are followed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RedirectPolicy {
    /// Redirects are not followed (the default). The 3xx response is returned to the caller
    /// as-is, so a redirecting endpoint is noticed and fixed rather than silently chased.
    /// This is what MCP requires: a redirect could otherwise bounce a POST, and its
    /// `Authorization` header, somewhere else.
    #[default]
    None,
    /// Redirects are followed, up to `max_hops` of them, and every hop is checked against
    /// the same rules as the first request before it is requested. A hop limit of `0`
    /// behaves like [`RedirectPolicy::None`].
    Revalidate {
        /// Maximum number of redirects followed in one chain.
        max_hops: usize,
    },
}

impl RedirectPolicy {
    /// Shorthand for [`RedirectPolicy::Revalidate`].
    pub fn revalidate(max_hops: usize) -> Self {
        RedirectPolicy::Revalidate { max_hops }
    }
}

/// One operator-approved exception to the "non-global addresses are never dialled" rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowlistEntry {
    /// An exact host name. The host may resolve to private addresses, and a local name
    /// (`localhost`) becomes reachable. It never opens a link-local or metadata address.
    Host(String),
    /// An IP address or CIDR. Private addresses inside it may be dialled for any host name.
    /// Link-local, metadata, documentation and reserved addresses inside it stay blocked.
    Network(IpNet),
}

/// The operator's allowlist of private hosts: the port of `mcp.allowed_private_hosts`.
///
/// By default only globally routable addresses are reachable. A self-hoster who runs MCP
/// servers or connectors on a private network opts in here, with exact host names and
/// networks:
///
/// ```
/// use net::Allowlist;
///
/// let allowlist = Allowlist::parse(["localhost", "mcp.internal", "10.20.0.0/16", "fd00::/8"]).unwrap();
/// assert_eq!(allowlist.hosts().collect::<Vec<_>>(), ["localhost", "mcp.internal"]);
/// assert_eq!(allowlist.networks().len(), 2);
/// ```
///
/// # This is an operator control, not a workspace setting
///
/// The list comes from environment or file configuration. It must never be writable by a
/// workspace admin, an agent or a routine: it is the one switch that lets requests reach
/// private networks. The PHP application kept `web_fetch_allowed_private_hosts` as a
/// workspace setting; this crate does not model that, because MCP and OAuth egress must not
/// be widenable from inside a workspace.
///
/// # What it can never open
///
/// Link-local ranges (`169.254.0.0/16`, `fe80::/10`), where every cloud metadata service
/// lives; the known metadata addresses outside link-local; the metadata host names; and
/// every documentation, benchmarking, multicast and reserved block. Entries that only cover
/// such addresses are rejected when the list is parsed, so a mis-typed entry fails loudly at
/// start-up instead of silently doing nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Allowlist {
    hosts: BTreeSet<String>,
    networks: Vec<IpNet>,
}

impl Allowlist {
    /// The empty allowlist: nothing but globally routable addresses is reachable.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Parses the configuration entries (for example the comma-separated
    /// `MCP_ALLOWED_PRIVATE_HOSTS` value).
    ///
    /// Each entry is a host name, an IP address or a CIDR, in lower case or not, with or
    /// without a trailing dot on a host name. Blank entries are skipped, because they are
    /// what a trailing comma produces. Anything else is an error, including an entry that
    /// could never take effect.
    pub fn parse(entries: impl IntoIterator<Item = impl AsRef<str>>) -> Result<Self, ConfigError> {
        let mut allowlist = Self::empty();
        for entry in entries {
            if let Some(parsed) = parse_entry(entry.as_ref())? {
                allowlist.insert(parsed);
            }
        }
        Ok(allowlist)
    }

    /// Builds an allowlist from entries that were parsed earlier.
    pub fn from_entries(entries: impl IntoIterator<Item = AllowlistEntry>) -> Self {
        let mut allowlist = Self::empty();
        for entry in entries {
            allowlist.insert(entry);
        }
        allowlist
    }

    /// Adds one entry. A network listed twice changes nothing; the first spelling is kept.
    fn insert(&mut self, entry: AllowlistEntry) {
        match entry {
            AllowlistEntry::Host(host) => {
                self.hosts.insert(host);
            }
            AllowlistEntry::Network(network) => {
                if !self.networks.contains(&network) {
                    self.networks.push(network);
                }
            }
        }
    }

    /// The allowlisted host names, lower case, without trailing dots, in sorted order.
    pub fn hosts(&self) -> impl Iterator<Item = &str> {
        self.hosts.iter().map(String::as_str)
    }

    /// The allowlisted networks in insertion order.
    pub fn networks(&self) -> &[IpNet] {
        &self.networks
    }

    /// `true` when nothing is allowlisted.
    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty() && self.networks.is_empty()
    }
}

impl fmt::Display for AllowlistEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AllowlistEntry::Host(host) => f.write_str(host),
            AllowlistEntry::Network(network) => fmt::Display::fmt(network, f),
        }
    }
}

impl AllowlistEntry {
    /// Parses one configuration entry: a host name, an IP address or a CIDR. `Ok(None)`
    /// means the entry was blank (which is what a trailing comma in a list produces).
    ///
    /// # Errors
    ///
    /// [`ConfigError::AllowlistEntry`] when the entry is none of those things, or could never
    /// take effect. See [`Allowlist`] for what the allowlist can and cannot open.
    pub fn parse(entry: &str) -> Result<Option<Self>, ConfigError> {
        parse_entry(entry)
    }
}

/// Parses one allowlist entry. `Ok(None)` means the entry was blank.
fn parse_entry(entry: &str) -> Result<Option<AllowlistEntry>, ConfigError> {
    let text = entry.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let invalid = |reason: &'static str| ConfigError::AllowlistEntry {
        entry: text.to_owned(),
        reason,
    };

    if let Some(network) = parse_network(text) {
        let span = match network {
            IpNet::V4(net) => {
                addr::contains_private_v4(u32::from(net.network()), u32::from(net.broadcast()))
            }
            IpNet::V6(net) => {
                addr::contains_private_v6(u128::from(net.network()), u128::from(net.broadcast()))
            }
        };
        if !span {
            return Err(invalid(
                "it covers only addresses that are always blocked (link-local and metadata, \
                 documentation, benchmarking, multicast or reserved ranges)",
            ));
        }
        return Ok(Some(AllowlistEntry::Network(network.trunc())));
    }

    let host = normalize_host(text);
    validate_hostname(&host).map_err(invalid)?;
    if METADATA_HOSTS.contains(&host.as_str()) {
        return Err(invalid(
            "cloud metadata host names can never be allowlisted",
        ));
    }
    Ok(Some(AllowlistEntry::Host(host)))
}

/// Parses an allowlist entry that names an address or network: `10.20.0.0/16`, `10.20.0.5`,
/// `fd00::/8`, `[::1]`, `[::1]/128`. A bare address is a network of one address; host bits
/// set in a CIDR are masked off by the caller.
fn parse_network(text: &str) -> Option<IpNet> {
    let (address, prefix) = match text.split_once('/') {
        Some((address, prefix)) => (address, Some(prefix)),
        None => (text, None),
    };
    // `[::1]` and `[::1]/128` are accepted as spellings of the address.
    let address = match address.strip_prefix('[') {
        Some(inner) => inner.strip_suffix(']')?,
        None => address,
    };
    let address: IpAddr = address.parse().ok()?;
    match prefix {
        None => Some(IpNet::from(address)),
        Some(prefix) => IpNet::new(address, prefix.parse().ok()?).ok(),
    }
}

/// Lower-cases a host name and drops its trailing dots. URL hosts and DNS names arrive in
/// either spelling (`Localhost.` and `localhost` are the same host), so every comparison in
/// this crate goes through here first.
pub(crate) fn normalize_host(host: &str) -> String {
    host.trim_end_matches('.').to_ascii_lowercase()
}

/// Accepts an exact, fully-qualified host name: letters, digits and hyphens in labels of
/// 1 to 63 characters, at most 253 characters, no wildcards.
fn validate_hostname(host: &str) -> Result<(), &'static str> {
    let not_a_hostname = "not a host name, IP address or CIDR";
    if host.is_empty() || host.len() > 253 {
        return Err(not_a_hostname);
    }
    let last_label = host.rsplit('.').next().unwrap_or_default();
    for label in host.split('.') {
        let valid = !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
        // A host whose last label is all digits is spelled as an IPv4 literal in every URL,
        // so the entry could never match one. It is almost always a mistyped address.
        if !valid || (label == last_label && label.bytes().all(|byte| byte.is_ascii_digit())) {
            return Err(not_a_hostname);
        }
    }
    Ok(())
}

/// What the client may connect to, and the limits it enforces.
///
/// Build one from operator configuration and hand it to [`SafeClient::new`](crate::SafeClient::new).
/// The default policy reaches globally routable addresses on ports 80 and 443 only, follows
/// no redirects, and times out after 10 seconds of connecting or 30 seconds in total.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetPolicy {
    allowlist: Allowlist,
    ports: PortPolicy,
    redirects: RedirectPolicy,
    connect_timeout: Duration,
    total_timeout: Duration,
}

impl Default for NetPolicy {
    fn default() -> Self {
        NetPolicy {
            allowlist: Allowlist::empty(),
            ports: PortPolicy::default(),
            redirects: RedirectPolicy::default(),
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            total_timeout: DEFAULT_TOTAL_TIMEOUT,
        }
    }
}

impl NetPolicy {
    /// The default policy: public addresses only, ports 80 and 443, no redirects.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the operator allowlist (the `mcp.allowed_private_hosts` configuration).
    ///
    /// # Errors
    ///
    /// [`ConfigError::AllowlistEntry`] for an entry that is not a host name, IP address or
    /// CIDR, or that could never take effect. The previous allowlist is kept.
    pub fn allow_private_hosts(
        &mut self,
        entries: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<&mut Self, ConfigError> {
        let allowlist = Allowlist::parse(entries)?;
        self.allowlist = allowlist;
        Ok(self)
    }

    /// Replaces the port allowlist. The default is 80 and 443. An empty list allows no port.
    pub fn ports(&mut self, ports: impl IntoIterator<Item = u16>) -> &mut Self {
        self.ports = PortPolicy::AllowList(ports.into_iter().collect());
        self
    }

    /// Allows any destination port.
    pub fn any_port(&mut self) -> &mut Self {
        self.ports = PortPolicy::Any;
        self
    }

    /// Sets how redirects are followed. The default is [`RedirectPolicy::None`].
    pub fn redirects(&mut self, policy: RedirectPolicy) -> &mut Self {
        self.redirects = policy;
        self
    }

    /// Sets how long establishing one connection may take, DNS lookup and TLS handshake
    /// included. The default is 10 seconds.
    pub fn connect_timeout(&mut self, timeout: Duration) -> &mut Self {
        self.connect_timeout = timeout;
        self
    }

    /// Sets how long one request may take, from the first connection attempt until the last
    /// byte of the response body. The default is 30 seconds.
    pub fn total_timeout(&mut self, timeout: Duration) -> &mut Self {
        self.total_timeout = timeout;
        self
    }

    /// The operator allowlist.
    pub fn allowlist(&self) -> &Allowlist {
        &self.allowlist
    }

    /// The port allowlist.
    pub fn port_policy(&self) -> &PortPolicy {
        &self.ports
    }

    /// The redirect policy.
    pub fn redirect_policy(&self) -> RedirectPolicy {
        self.redirects
    }

    /// The connect timeout.
    pub fn connect_timeout_limit(&self) -> Duration {
        self.connect_timeout
    }

    /// The total timeout.
    pub fn total_timeout_limit(&self) -> Duration {
        self.total_timeout
    }

    /// Checks a URL against every rule that can be checked without a DNS lookup.
    ///
    /// This runs before a request is sent and on every redirect hop. It does not resolve
    /// names: a host name that resolves to a private address passes here and is refused
    /// later, at connect time, by the resolver filter (which is the only place a DNS answer
    /// can be checked without opening a re-binding window).
    ///
    /// # Errors
    ///
    /// [`Error::Blocked`] with the first rule the URL breaks: length, scheme, embedded
    /// credentials, host name, an IP literal that is not globally routable and not covered
    /// by the allowlist, or port. The address is reported before the port, so a metadata
    /// URL is refused as what it is rather than as "port 80 is not allowed".
    pub fn check_url(&self, url: &Url) -> Result<(), Error> {
        if url.as_str().len() > MAX_URL_LEN {
            return Err(Reason::UrlTooLong.into());
        }

        let scheme = url.scheme();
        if scheme != "http" && scheme != "https" {
            return Err(Reason::Scheme {
                scheme: scheme.to_owned(),
            }
            .into());
        }

        // Credentials in a URL end up in logs and error messages; the caller sends an
        // `Authorization` header instead.
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Reason::Credentials.into());
        }

        match url.host() {
            Some(Host::Ipv4(address)) => {
                self.check_address(&address.to_string(), IpAddr::V4(address))
            }
            Some(Host::Ipv6(address)) => {
                self.check_address(&address.to_string(), IpAddr::V6(address))
            }
            Some(Host::Domain(name)) => self.check_name(&normalize_host(name)),
            // http and https URLs always have a host; an empty one is refused like any other.
            None => Err(Reason::Hostname {
                host: String::new(),
            }
            .into()),
        }?;

        // Only http and https reach this point, so the scheme always has a default port.
        let port = url.port_or_known_default().unwrap_or(80);
        if !self.ports.allows(port) {
            return Err(Reason::Port { port }.into());
        }
        Ok(())
    }

    /// Checks a host name (lower case, no trailing dot) against the rules that do not need
    /// an address: metadata names, and local names unless they are allowlisted.
    pub fn check_name(&self, host: &str) -> Result<(), Error> {
        // Invariant: metadata names are refused before the allowlist is consulted. No entry
        // can permit them.
        if METADATA_HOSTS.contains(&host) {
            return Err(Reason::Hostname {
                host: host.to_owned(),
            }
            .into());
        }
        let local = host == LOCALHOST || host.ends_with(LOCALHOST_SUFFIX);
        if local && !self.allowlist.hosts.contains(host) {
            return Err(Reason::Hostname {
                host: host.to_owned(),
            }
            .into());
        }
        Ok(())
    }

    /// Checks an IP literal. The HTTP connector does not consult a resolver for a literal
    /// host, so this is the only place a literal is ever looked at.
    pub fn check_address(&self, host: &str, address: IpAddr) -> Result<(), Error> {
        if self.permits_address(host, address) {
            Ok(())
        } else {
            Err(Reason::Address {
                denied: DeniedAddress {
                    host: host.to_owned(),
                    ip: addr::canonical(address),
                    class: addr::classify(address),
                },
            }
            .into())
        }
    }

    /// The decision every path converges on: may `host` (lower case, no trailing dot) be
    /// connected to at `address`?
    ///
    /// A globally routable address is always allowed. A [`AddressClass::Forbidden`] address
    /// never is. A [`AddressClass::Private`] address is allowed only when the host name is
    /// allowlisted exactly, or the address falls inside an allowlisted network.
    pub fn permits_address(&self, host: &str, address: IpAddr) -> bool {
        match addr::classify(address) {
            AddressClass::Global => true,
            AddressClass::Forbidden => false,
            AddressClass::Private => {
                // Invariant: an allowlist entry opens a private address only through these two
                // doors. Nothing else in the crate can make a private address reachable.
                //
                // An address is matched in every spelling that names the same host: as
                // written, in canonical form (IPv4-mapped becomes IPv4), as IPv4-mapped
                // (so an entry written that way covers the IPv4 address), and as the IPv4
                // address behind a NAT64 prefix.
                let canonical = addr::canonical(address);
                let mapped = match canonical {
                    IpAddr::V4(v4) => IpAddr::V6(v4.to_ipv6_mapped()),
                    IpAddr::V6(_) => canonical,
                };
                let embedded = addr::embedded_ipv4(address).map(IpAddr::V4);
                self.allowlist.hosts.contains(host)
                    || self.allowlist.networks.iter().any(|network| {
                        network.contains(&address)
                            || network.contains(&canonical)
                            || network.contains(&mapped)
                            || embedded.is_some_and(|embedded| network.contains(&embedded))
                    })
            }
        }
    }

    /// `true` when `host` (lower case, no trailing dot) is allowlisted exactly.
    pub fn permits_host(&self, host: &str) -> bool {
        self.allowlist.hosts.contains(host)
    }

    /// Checks the limits that must be positive before a client is built from this policy.
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        if self.connect_timeout.is_zero() {
            return Err(ConfigError::ZeroTimeout {
                which: "connect timeout",
            });
        }
        if self.total_timeout.is_zero() {
            return Err(ConfigError::ZeroTimeout {
                which: "total timeout",
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use ipnet::IpNet;

    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).expect("test URLs are well formed")
    }

    /// Checks a URL against the default policy and returns the reason it was refused.
    fn reason(text: &str) -> Reason {
        match NetPolicy::new().check_url(&url(text)) {
            Err(Error::Blocked(reason)) => reason,
            other => panic!("{text}: expected the default policy to refuse this, got {other:?}"),
        }
    }

    fn blocked(text: &str) {
        let error = match NetPolicy::new().check_url(&url(text)) {
            Err(error) => error,
            Ok(()) => panic!("{text}: expected the default policy to refuse this"),
        };
        assert!(error.is_blocked(), "{text}: {error:?}");
    }

    fn allowed(policy: &NetPolicy, text: &str) {
        assert!(policy.check_url(&url(text)).is_ok(), "{text}");
    }

    #[test]
    fn default_policy_is_public_addresses_on_ports_80_and_443_without_redirects() {
        let policy = NetPolicy::default();
        assert!(policy.allowlist().is_empty());
        assert_eq!(policy.port_policy(), &PortPolicy::http_and_https());
        assert_eq!(policy.redirect_policy(), RedirectPolicy::None);
        assert_eq!(policy.connect_timeout_limit(), Duration::from_secs(10));
        assert_eq!(policy.total_timeout_limit(), Duration::from_secs(30));
    }

    #[test]
    fn only_http_and_https_are_allowed() {
        for text in [
            "file:///etc/passwd",
            "ftp://example.com/x",
            "ws://example.com/x",
            "wss://example.com/x",
            "gopher://example.com/",
            "ssh://example.com/",
            "dict://example.com/",
            "data:text/plain,hello",
        ] {
            let Reason::Scheme { scheme } = reason(text) else {
                panic!("{text} must be refused for its scheme")
            };
            assert!(!scheme.is_empty(), "{text}");
        }
        allowed(&NetPolicy::new(), "http://example.com/");
        allowed(&NetPolicy::new(), "https://example.com/");
    }

    #[test]
    fn urls_with_embedded_credentials_are_refused() {
        assert_eq!(
            reason("http://user:secret@example.com/"),
            Reason::Credentials
        );
        assert_eq!(reason("http://user@example.com/"), Reason::Credentials);
        // An empty user name with a password separator still counts as credentials.
        assert_eq!(reason("http://:secret@example.com/"), Reason::Credentials);
        allowed(&NetPolicy::new(), "http://example.com/user:secret");
    }

    #[test]
    fn oversized_urls_are_refused_before_being_parsed() {
        let long = format!("http://example.com/{}", "a".repeat(MAX_URL_LEN));
        assert_eq!(reason(&long), Reason::UrlTooLong);
        let fits = format!("http://example.com/{}", "a".repeat(MAX_URL_LEN - 19));
        assert_eq!(fits.len(), MAX_URL_LEN);
        allowed(&NetPolicy::new(), &fits);
    }

    #[test]
    fn only_allowlisted_ports_are_allowed() {
        assert_eq!(
            reason("http://example.com:8080/"),
            Reason::Port { port: 8080 }
        );
        assert_eq!(
            reason("https://example.com:8443/"),
            Reason::Port { port: 8443 }
        );
        assert_eq!(reason("http://example.com:1/"), Reason::Port { port: 1 });
        // The scheme's default port is what a URL without a port connects to.
        allowed(&NetPolicy::new(), "http://example.com/");
        allowed(&NetPolicy::new(), "https://example.com/");
        allowed(&NetPolicy::new(), "http://example.com:80/");
        allowed(&NetPolicy::new(), "https://example.com:443/");
        allowed(&NetPolicy::new(), "http://example.com:443/");

        let mut policy = NetPolicy::new();
        policy.ports([8443, 9000]);
        allowed(&policy, "https://example.com:8443/");
        allowed(&policy, "http://example.com:9000/");
        assert!(
            !policy.port_policy().allows(80),
            "the default ports are replaced"
        );
        blocked_with(&policy, "http://example.com/");

        let mut policy = NetPolicy::new();
        policy.any_port();
        allowed(&policy, "http://example.com:1/");
        allowed(&policy, "http://example.com:65535/");

        let mut policy = NetPolicy::new();
        policy.ports([]);
        blocked_with(&policy, "http://example.com/");
    }

    fn blocked_with(policy: &NetPolicy, text: &str) {
        assert!(policy.check_url(&url(text)).is_err(), "{text}");
    }

    #[test]
    fn ip_literals_are_classified_before_sending() {
        // Every shorthand the URL parser folds into an IPv4 literal.
        for text in [
            "http://127.0.0.1/",
            "http://127.0.0.1:80/",
            "http://127.1/",
            "http://2130706433/",
            "http://0x7f.0.0.1/",
            "http://0x7f000001/",
            "http://0177.0.0.1/",
            "http://017700000001/",
            "http://localhost/",
            "http://LOCALHOST/",
            "http://localhost./",
            "http://a.localhost/",
            "http://10.0.0.1/",
            "http://172.16.0.1/",
            "http://192.168.1.1/",
            "http://100.64.0.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.100.100.200/latest/meta-data/",
            "http://[::1]/",
            "http://[::]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:169.254.169.254]/",
            "http://[fd00::1]/",
            "http://[fd00:ec2::254]/",
            "http://[fe80::1]/",
            "http://[64:ff9b::7f00:1]/",
            "http://[64:ff9b::a9fe:a9fe]/",
            "http://[2002:7f00:1::]/",
            "http://[2001:db8::1]/",
            "http://[fec0::1]/",
            "http://0.0.0.0/",
            "http://224.0.0.1/",
            "http://240.0.0.1/",
            "http://192.0.2.1/",
            "http://198.18.0.1/",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://metadata.goog/computeMetadata/v1/",
        ] {
            blocked(text);
        }

        for text in [
            "http://8.8.8.8/",
            "http://0x08080808/",
            "http://[2001:4860:4860::8888]/",
            "http://[::ffff:8.8.8.8]/",
            "http://[64:ff9b::808:808]/",
        ] {
            allowed(&NetPolicy::new(), text);
        }
    }

    #[test]
    fn literal_refusals_name_the_address_and_its_class() {
        let policy = NetPolicy::new();
        for (text, host, ip, class) in [
            (
                "http://10.0.0.1/",
                "10.0.0.1",
                "10.0.0.1",
                AddressClass::Private,
            ),
            (
                "http://2130706433/",
                "127.0.0.1",
                "127.0.0.1",
                AddressClass::Private,
            ),
            (
                "http://[::ffff:10.0.0.1]/",
                "::ffff:10.0.0.1",
                "10.0.0.1",
                AddressClass::Private,
            ),
            (
                "http://[fd00::1]/",
                "fd00::1",
                "fd00::1",
                AddressClass::Private,
            ),
            (
                "http://169.254.169.254/",
                "169.254.169.254",
                "169.254.169.254",
                AddressClass::Forbidden,
            ),
        ] {
            let expected = Reason::Address {
                denied: DeniedAddress {
                    host: host.to_owned(),
                    ip: IpAddr::from_str(ip).unwrap(),
                    class,
                },
            };
            assert_eq!(
                policy.check_url(&url(text)),
                Err(Error::Blocked(expected.clone())),
                "{text}"
            );
            let message = policy.check_url(&url(text)).unwrap_err().to_string();
            assert!(message.contains(ip), "{message}");
            assert!(message.contains(&class.to_string()), "{message}");
        }
        // A globally routable literal on a port that is not allowed is refused for the port.
        let message = policy
            .check_url(&url("http://8.8.8.8:8080/"))
            .unwrap_err()
            .to_string();
        assert!(message.contains("8080"), "{message}");
    }

    #[test]
    fn public_host_names_pass_without_resolution() {
        for text in [
            "http://example.com/",
            "https://api.example.com:443/v1",
            "http://xn--bcher-kva.example/",
            "http://example.com./",
        ] {
            allowed(&NetPolicy::new(), text);
        }
    }

    #[test]
    fn allowlist_entries_are_parsed_or_rejected() {
        let allowlist = Allowlist::parse([
            " mcp.internal ",
            "LOCALHOST",
            "k8s.internal.",
            "10.20.0.0/16",
            "192.168.5.9/24",
            "fd00::/8",
            "[::1]/128",
            "[fd00:ec2::24]",
            "172.16.4.5",
            "",
            "   ",
        ])
        .unwrap();
        assert_eq!(
            allowlist.hosts().collect::<Vec<_>>(),
            ["k8s.internal", "localhost", "mcp.internal"]
        );
        let networks = allowlist
            .networks()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        assert_eq!(
            networks,
            [
                "10.20.0.0/16",
                "192.168.5.0/24",
                "fd00::/8",
                "::1/128",
                "fd00:ec2::24/128",
                "172.16.4.5/32",
            ]
        );
        assert!(!allowlist.is_empty());
        assert!(Allowlist::empty().is_empty());
    }

    #[test]
    fn allowlist_entries_that_could_never_take_effect_are_rejected() {
        for (entry, reason) in [
            ("169.254.0.0/16", "always blocked"),
            ("169.254.169.254", "always blocked"),
            ("fe80::/10", "always blocked"),
            ("100.100.100.200", "always blocked"),
            ("[fd00:ec2::254]", "always blocked"),
            ("[fd00:ec2::23]/128", "always blocked"),
            ("192.0.2.0/24", "always blocked"),
            ("198.18.0.0/15", "always blocked"),
            ("224.0.0.0/4", "always blocked"),
            ("0.0.0.0/8", "always blocked"),
            ("2001:db8::/32", "always blocked"),
            ("2002::/16", "always blocked"),
            ("::2/127", "always blocked"),
            ("metadata.google.internal", "metadata"),
            ("metadata.goog", "metadata"),
            ("METADATA.GOOG.", "metadata"),
            ("*.example.com", "not a host name"),
            ("https://mcp.internal", "not a host name"),
            ("mcp.internal:8000", "not a host name"),
            ("mcp.internal/path", "not a host name"),
            ("10.20.0.256", "not a host name"),
            ("mcp_internal", "not a host name"),
            ("-bad.example", "not a host name"),
            ("bad-.example", "not a host name"),
            ("10.20.0.0/33", "not a host name"),
            ("fd00::/129", "not a host name"),
            ("10.20.0.0/", "not a host name"),
            ("10.20.0.0/8/9", "not a host name"),
            ("[::1", "not a host name"),
            ("[::1]x", "not a host name"),
            ("fd00::/8x", "not a host name"),
        ] {
            let error = Allowlist::parse([entry]).expect_err(entry);
            let ConfigError::AllowlistEntry {
                entry: reported,
                reason: reported_reason,
            } = error
            else {
                panic!("{entry}: expected an allowlist entry error")
            };
            assert_eq!(reported, entry.trim(), "{entry}");
            assert!(
                reported_reason.contains(reason),
                "{entry}: {reported_reason}"
            );
        }
    }

    #[test]
    fn entries_that_cover_both_private_and_always_blocked_addresses_are_accepted() {
        // The entry is accepted; only its private addresses are ever permitted.
        let allowlist =
            Allowlist::parse(["0.0.0.0/0", "::/0", "100.64.0.0/10", "fc00::/7"]).unwrap();
        assert_eq!(allowlist.networks().len(), 4);
        let mut policy = NetPolicy::new();
        policy.allow_private_hosts(["0.0.0.0/0", "::/0"]).unwrap();
        policy.any_port();
        allowed(&policy, "http://127.0.0.1/");
        allowed(&policy, "http://10.0.0.1/");
        allowed(&policy, "http://[fd12::1]/");
        blocked_with(&policy, "http://169.254.169.254/");
        blocked_with(&policy, "http://100.100.100.200/");
        blocked_with(&policy, "http://[fd00:ec2::254]/");
        blocked_with(&policy, "http://192.0.2.1/");
        blocked_with(&policy, "http://0.0.0.0/");
        blocked_with(&policy, "http://[fe80::1]/");
        blocked_with(&policy, "http://metadata.google.internal/");
    }

    #[test]
    fn allowlisted_networks_open_their_private_addresses_for_any_host() {
        let mut policy = NetPolicy::new();
        policy
            .allow_private_hosts(["10.20.0.0/16", "fd00::/8"])
            .unwrap();
        policy.ports([8080]);
        allowed(&policy, "http://10.20.3.4:8080/");
        allowed(&policy, "http://[fd12::5]:8080/");
        blocked_with(&policy, "http://10.21.0.1:8080/");
        blocked_with(&policy, "http://127.0.0.1:8080/");

        // The resolver path asks the same question.
        assert!(policy.permits_address("anything.example", IpAddr::from_str("10.20.0.9").unwrap()));
        assert!(
            !policy.permits_address("anything.example", IpAddr::from_str("10.21.0.9").unwrap())
        );
    }

    #[test]
    fn allowlisted_host_names_open_private_answers_but_not_forbidden_ones() {
        let mut policy = NetPolicy::new();
        policy.allow_private_hosts(["mcp.internal"]).unwrap();
        allowed(&policy, "http://mcp.internal/");
        // Without the entry the host name itself is fine; only its private answer would be refused.
        allowed(&NetPolicy::new(), "http://mcp.internal/");

        let ip = |text: &str| IpAddr::from_str(text).unwrap();
        assert!(policy.permits_address("mcp.internal", ip("10.0.0.5")));
        assert!(policy.permits_address("mcp.internal", ip("127.0.0.1")));
        assert!(policy.permits_address("mcp.internal", ip("8.8.8.8")));
        assert!(!policy.permits_address("mcp.internal", ip("169.254.169.254")));
        assert!(!policy.permits_address("mcp.internal", ip("100.100.100.200")));
        assert!(!policy.permits_address("mcp.internal", ip("192.0.2.1")));
        assert!(!policy.permits_address("other.internal", ip("10.0.0.5")));
        assert!(!policy.permits_address("mcp.internal.example", ip("10.0.0.5")));
    }

    #[test]
    fn mapped_and_nat64_spellings_of_private_addresses_follow_the_ipv4_rules() {
        let mut policy = NetPolicy::new();
        policy.allow_private_hosts(["10.0.0.0/8"]).unwrap();
        policy.any_port();
        allowed(&policy, "http://[::ffff:10.1.2.3]/");
        allowed(&policy, "http://[64:ff9b::10.1.2.3]/");
        blocked_with(&policy, "http://[::ffff:192.168.1.1]/");
        blocked_with(&policy, "http://[64:ff9b::c0a8:101]/");
        blocked_with(&policy, "http://[::ffff:169.254.169.254]/");

        // An IPv4-mapped CIDR entry is honoured as written.
        let mut policy = NetPolicy::new();
        policy
            .allow_private_hosts(["[::ffff:192.168.0.0]/112"])
            .unwrap();
        assert!(
            policy
                .check_address("192.168.1.1", "192.168.1.1".parse().unwrap())
                .is_ok()
        );
        assert!(
            policy
                .check_address("192.168.1.1", "::ffff:192.168.1.1".parse().unwrap())
                .is_ok()
        );
    }

    #[test]
    fn localhost_is_reachable_only_when_listed() {
        let mut policy = NetPolicy::new();
        policy.allow_private_hosts(["127.0.0.0/8"]).unwrap();
        // The CIDR covers the address, but the name `localhost` is refused by name first.
        assert_eq!(
            reason("http://localhost/"),
            Reason::Hostname {
                host: "localhost".to_owned()
            }
        );
        blocked_with(&policy, "http://localhost/");
        policy
            .allow_private_hosts(["127.0.0.0/8", "localhost"])
            .unwrap();
        allowed(&policy, "http://localhost/");
        allowed(&policy, "http://Localhost./");
        blocked_with(&policy, "http://a.localhost/");
        assert!(policy.permits_host("localhost"));
        assert!(!policy.permits_host("a.localhost"));
    }

    #[test]
    fn a_failed_allowlist_update_keeps_the_previous_entries() {
        let mut policy = NetPolicy::new();
        policy.allow_private_hosts(["10.0.0.0/8"]).unwrap();
        let error = policy
            .allow_private_hosts(["10.0.0.0/8", "169.254.0.0/16"])
            .unwrap_err();
        assert!(error.to_string().contains("169.254.0.0/16"));
        assert_eq!(
            policy
                .allowlist()
                .networks()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["10.0.0.0/8"]
        );
    }

    #[test]
    fn from_entries_builds_the_same_allowlist_as_parse() {
        let entry = AllowlistEntry::parse("10.0.0.0/8").unwrap().unwrap();
        let built =
            Allowlist::from_entries([AllowlistEntry::Host("localhost".to_owned()), entry.clone()]);
        let parsed = Allowlist::parse(["localhost", "10.0.0.0/8"]).unwrap();
        assert_eq!(built, parsed);
        assert_eq!(entry.to_string(), "10.0.0.0/8");
        assert_eq!(AllowlistEntry::Host("a.b".to_owned()).to_string(), "a.b");
        let net = IpNet::from_str("10.0.0.0/8").unwrap();
        assert_eq!(net.trunc().to_string(), "10.0.0.0/8");
    }

    #[test]
    fn zero_timeouts_are_rejected_when_the_client_is_built() {
        NetPolicy::new().validate().unwrap();
        let mut policy = NetPolicy::new();
        policy.connect_timeout(Duration::ZERO);
        assert_eq!(
            policy.validate(),
            Err(ConfigError::ZeroTimeout {
                which: "connect timeout"
            })
        );
        let mut policy = NetPolicy::new();
        policy.total_timeout(Duration::ZERO);
        assert_eq!(
            policy.validate(),
            Err(ConfigError::ZeroTimeout {
                which: "total timeout"
            })
        );
        let mut policy = NetPolicy::new();
        policy.redirects(RedirectPolicy::revalidate(3));
        assert_eq!(
            policy.redirect_policy(),
            RedirectPolicy::Revalidate { max_hops: 3 }
        );
    }

    #[test]
    fn idna_spellings_of_blocked_names_do_not_slip_through() {
        // Whatever the URL parser does with these spellings, a host that comes out as
        // `localhost` or under it is refused. A different name is an ordinary host and is
        // left to the address filter.
        let policy = NetPolicy::new();
        for text in [
            "http://ⓛocalhost/",
            "http://ＬＯＣＡＬＨＯＳＴ/",
            "http://local\u{3002}host/",
            "http://LOCALHOST./",
        ] {
            let Ok(url) = Url::parse(text) else {
                continue;
            };
            let Some(host) = url.host_str() else {
                continue;
            };
            let host = normalize_host(host);
            let local = host == "localhost" || host.ends_with(".localhost");
            assert_eq!(policy.check_url(&url).is_err(), local, "{text} -> {url}");
        }
    }
}
