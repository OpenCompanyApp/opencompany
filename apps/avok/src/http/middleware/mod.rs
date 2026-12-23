//! Ingress trust policy, configured before routes are mounted.

pub(crate) mod gateway;

use std::{error::Error, net::IpAddr};

use laravel::{config::Env, http::HeaderValue};
use url::Url;

mod api_throttle;
mod matched_route;
pub(crate) use api_throttle::ApiThrottle;
pub(crate) use matched_route::MatchedRoute;

/// Exact permitted HTTP hosts and the directly connected peers trusted to forward headers.
/// Artifact and form origins can use different hosts from the application.
pub(crate) struct Ingress {
    pub(crate) hosts: Vec<String>,
    pub(crate) proxies: Vec<String>,
    pub(crate) cors_origins: Vec<HeaderValue>,
}

impl Ingress {
    /// Validate ingress configuration without returning raw environment values.
    pub(crate) fn from_env(env: &Env) -> Result<Self, Box<dyn Error>> {
        let app_url = env
            .get::<String>("APP_URL")
            .unwrap_or_else(|| "http://localhost".into());
        let mut hosts =
            vec![origin_host(&app_url, false).ok_or("APP_URL must be an HTTP(S) URL.")?];
        for host in list(env, "TRUSTED_HOSTS") {
            if host.parse::<IpAddr>().is_err()
                && !host.split('.').all(|label| {
                    !label.is_empty()
                        && label
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                })
            {
                return Err("TRUSTED_HOSTS must contain exact hostnames or IP addresses.".into());
            }
            hosts.push(host.to_ascii_lowercase());
        }
        for key in ["ARTIFACT_ORIGIN", "FORM_ORIGIN"] {
            if let Some(origin) = env.get::<String>(key) {
                hosts.push(
                    origin_host(&origin, true)
                        .ok_or("Artifact and form origins must be HTTP(S) origins.")?,
                );
            }
        }
        let proxies = list(env, "TRUSTED_PROXIES");
        // Validate now so startup never silently falls back to trusting a wider set.
        if !proxies.iter().all(|proxy| {
            proxy == "*" || proxy.parse::<IpAddr>().is_ok() || proxy.parse::<ipnet::IpNet>().is_ok()
        }) {
            return Err("TRUSTED_PROXIES must contain IP addresses, CIDRs, or *.".into());
        }
        let cors_origins = list(env, "CORS_ALLOWED_ORIGINS")
            .iter()
            .map(|value| {
                parse_origin(value, true)
                    .and_then(|url| url.origin().ascii_serialization().parse().ok())
                    .ok_or("CORS_ALLOWED_ORIGINS must contain exact HTTP(S) origins.")
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            hosts,
            proxies,
            cors_origins,
        })
    }
}

/// Read the exact hostname without creating a wildcard trust pattern.
fn origin_host(value: &str, exact_origin: bool) -> Option<String> {
    parse_origin(value, exact_origin)?
        .host_str()
        .map(str::to_ascii_lowercase)
}

fn parse_origin(value: &str, exact_origin: bool) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none_or(|host| host.contains('*'))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
        || (exact_origin && url.path() != "/")
    {
        return None;
    }
    Some(url)
}

fn list(env: &Env, key: &str) -> Vec<String> {
    env.get::<String>(key)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}
