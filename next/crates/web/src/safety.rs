//! Workspace domain restrictions and validation before external disclosure.

use std::{net::IpAddr, sync::Arc, time::Duration};

use net::{HickoryLookup, Lookup, NetPolicy, Url};

use crate::{WebError, php_compat::trim, value_objects::normalize_domains};

/// Workspace domain restrictions. Request filters can only narrow these rules.
#[derive(Debug, Clone, Default)]
pub struct WebAccessPolicy {
    allowed: Vec<String>,
    blocked: Vec<String>,
}

impl WebAccessPolicy {
    /// Normalize the workspace's configured allow and block lists.
    pub fn new(allowed: &[String], blocked: &[String]) -> Self {
        Self {
            allowed: normalize_domains(allowed),
            blocked: normalize_domains(blocked),
        }
    }

    /// Check a host against the intersection of allow lists and union of block lists.
    pub fn allows_host(&self, host: &str, allowed: &[String], blocked: &[String]) -> bool {
        let host = trim(host).trim_end_matches('.').to_ascii_lowercase();
        (self.allowed.is_empty() || matches_any(&host, &self.allowed))
            && (allowed.is_empty() || matches_any(&host, &normalize_domains(allowed)))
            && !matches_any(&host, &self.blocked)
            && !matches_any(&host, &normalize_domains(blocked))
    }

    /// Apply workspace and request policy to a host-bearing URL.
    pub fn assert_url_allowed(
        &self,
        input: &str,
        allowed: &[String],
        blocked: &[String],
    ) -> Result<(), WebError> {
        let host = crate::php_compat::url::parse_url_host(input)
            .filter(|host| !host.is_empty())
            .ok_or_else(|| WebError::permanent("URL host is required."))?;
        self.check_host(&host.to_ascii_lowercase(), allowed, blocked)
    }

    /// Check the canonical host of a URL that will be dispatched.
    pub fn check(&self, input: &str) -> Result<Url, WebError> {
        let url = Url::parse(input).map_err(|_| WebError::permanent("URL host is required."))?;
        let host = url
            .host_str()
            .ok_or_else(|| WebError::permanent("URL host is required."))?;
        self.check_host(host, &[], &[])?;
        Ok(url)
    }

    /// All policy failures stop fallback.
    fn check_host(
        &self,
        host: &str,
        allowed: &[String],
        blocked: &[String],
    ) -> Result<(), WebError> {
        if self.allows_host(host, allowed, blocked) {
            Ok(())
        } else {
            Err(WebError::permanent(format!(
                "URL host [{host}] is blocked by workspace web access policy."
            )))
        }
    }
}

/// Parse and bound an HTTP target before checking policy or building a provider request.
pub(crate) fn page_url(input: &str) -> Result<Url, WebError> {
    if input.len() > net::MAX_URL_LEN {
        return Err(WebError::provider("URL is too long."));
    }
    let raw = crate::php_compat::url::parse(input)
        .filter(|parsed| parsed.host.as_ref().is_some_and(|host| !host.is_empty()))
        .ok_or_else(|| WebError::provider("URL is invalid."))?;
    let url = Url::parse(input).map_err(|_| WebError::provider("URL is invalid."))?;
    if url.host_str().is_none() {
        return Err(WebError::provider("URL is invalid."));
    }
    if !matches!(url.scheme(), "http" | "https") {
        return Err(WebError::provider("Only http and https URLs are allowed."));
    }
    if raw.user.is_some()
        || raw.password.is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(WebError::provider(
            "URLs with embedded credentials are not allowed.",
        ));
    }
    Ok(url)
}

/// Keep network diagnostics stable without exposing a URL or credentials.
pub(crate) fn network_error(error: net::Error) -> WebError {
    let message = match error.reason() {
        Some(net::Reason::Hostname { host }) => format!("Blocked internal hostname: {host}"),
        Some(net::Reason::Address { denied }) => {
            format!(
                "Blocked private or reserved address for host '{}'.",
                denied.host
            )
        }
        _ => error.to_string(),
    };
    WebError::provider(message)
}

/// A rule matches its domain and subdomains at a label boundary.
pub(crate) fn matches_any(host: &str, rules: &[String]) -> bool {
    let host = canonical_domain(host);
    rules.iter().any(|rule| {
        let rule = canonical_domain(rule);
        !rule.is_empty()
            && (host == rule
                || host
                    .strip_suffix(rule.as_ref())
                    .is_some_and(|prefix| prefix.ends_with('.')))
    })
}

/// DNS treats both IDNA spellings and the optional root label as equivalent.
fn canonical_domain(value: &str) -> std::borrow::Cow<'_, str> {
    let host = value.trim_end_matches('.');
    if !host.is_ascii()
        && let Ok(mut url) = Url::parse("https://example.invalid/")
        && url.set_host(Some(host)).is_ok()
        && let Some(host) = url.host_str()
    {
        return std::borrow::Cow::Owned(host.trim_end_matches('.').to_owned());
    }
    std::borrow::Cow::Borrowed(host)
}

/// Resolves targets before their URLs can be shared with a third-party reader.
///
/// The policy has no private host allowlist. It requires all returned addresses
/// to be public because the third party chooses which address to contact.
pub struct PublicTargets {
    lookup: Arc<dyn Lookup>,
}

impl PublicTargets {
    /// Use the system DNS resolver.
    pub fn new() -> Result<Self, WebError> {
        Ok(Self::with_lookup(Arc::new(
            HickoryLookup::from_system_conf()?,
        )))
    }

    /// Supply the resolver explicitly for applications and deterministic tests.
    pub fn with_lookup(lookup: Arc<dyn Lookup>) -> Self {
        Self { lookup }
    }

    /// Check syntax and DNS before sending the URL to a reader.
    pub async fn check(&self, url: &Url) -> Result<(), WebError> {
        let policy = NetPolicy::new();
        policy.check_url(url).map_err(network_error)?;
        let host = url.host_str().unwrap_or_default().trim_end_matches('.');
        if host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok() {
            return Ok(());
        }
        let addresses = tokio::time::timeout(Duration::from_secs(5), self.lookup.lookup(host))
            .await
            .ok()
            .and_then(Result::ok)
            .filter(|addresses| !addresses.is_empty())
            .ok_or_else(|| WebError::provider(format!("Could not resolve host '{host}'.")))?;
        for address in addresses {
            policy.check_address(host, address).map_err(network_error)?;
        }
        Ok(())
    }
}
