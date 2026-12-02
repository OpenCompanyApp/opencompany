//! Reject ambiguous or unsafe connection URLs before passing them to a driver.

use std::collections::BTreeSet;
use std::fmt;
use std::net::IpAddr;

use laravel::config::Env;
use percent_encoding::percent_decode_str;
use url::{Host, Url};

/// Startup failure with a fixed message and no connection values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DatabaseUrlError(&'static str);

impl fmt::Display for DatabaseUrlError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(self.0)
    }
}

impl std::error::Error for DatabaseUrlError {}

/// Validate the exact URL that will be handed to Laravel. The small parameter allowlist
/// excludes endpoint overrides and server options, including changes to the search path.
pub fn validate_url(source: &str, testing: bool) -> Result<Url, DatabaseUrlError> {
    let invalid = DatabaseUrlError("DATABASE_URL must be an explicit PostgreSQL URL.");
    let url = Url::parse(source).map_err(|_| invalid)?;
    if !matches!(url.scheme(), "postgres" | "postgresql")
        || source.chars().any(|c| c.is_whitespace() || c.is_control())
        || url.fragment().is_some()
        || !valid_host(&url)
    {
        return Err(invalid);
    }
    let username = percent_decode_str(url.username())
        .decode_utf8()
        .map_err(|_| invalid)?;
    if username.is_empty()
        || username
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(DatabaseUrlError("DATABASE_URL requires an explicit user."));
    }
    let database = url.path().strip_prefix('/').unwrap_or_default();
    if database.is_empty()
        || database.len() > if testing { 40 } else { 63 }
        || !database
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return Err(DatabaseUrlError(
            "DATABASE_URL requires a simple explicit database name.",
        ));
    }
    if testing && !database.ends_with("_test") {
        return Err(DatabaseUrlError(
            "The test database base name must end in _test.",
        ));
    }

    let mut keys = BTreeSet::new();
    for (key, value) in url.query_pairs() {
        let valid = match key.as_ref() {
            "sslmode" => matches!(
                value.as_ref(),
                "disable" | "allow" | "prefer" | "require" | "verify-ca" | "verify-full"
            ),
            "sslrootcert" | "sslcert" | "sslkey" | "application_name" => {
                !value.is_empty() && !value.chars().any(char::is_control)
            }
            "statement-cache-capacity" => value.parse::<usize>().is_ok(),
            _ => false,
        };
        if !valid || !keys.insert(key) {
            return Err(DatabaseUrlError(
                "DATABASE_URL contains an unsupported, invalid, or repeated parameter.",
            ));
        }
    }
    Ok(url)
}

fn valid_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(host)) => host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-')),
        Some(Host::Ipv4(_) | Host::Ipv6(_)) => true,
        None => false,
    }
}

/// Read the shared dotenv vocabulary. If DATABASE_URL is absent, encode Laravel PHP's
/// DB_* values as an explicit PostgreSQL URL. Replica overrides are reserved until they
/// can go through the same trust boundary and separate test-database handling.
pub(crate) fn source(env: &Env, testing: bool) -> Result<Url, DatabaseUrlError> {
    if env.get::<String>("DB_WRITE_URL").is_some() || env.get::<String>("DB_READ_HOSTS").is_some() {
        return Err(DatabaseUrlError(
            "Database replica overrides are unsupported.",
        ));
    }
    if let Some(url) = env.get::<String>("DATABASE_URL") {
        return validate_url(&url, testing);
    }
    if testing {
        return Err(DatabaseUrlError("Tests require an explicit DATABASE_URL."));
    }
    if let Some(url) = env.get::<String>("DB_URL") {
        return validate_url(&url, false);
    }
    if !matches!(
        env.get::<String>("DB_CONNECTION").as_deref(),
        None | Some("pgsql" | "postgres")
    ) {
        return Err(DatabaseUrlError("DB_CONNECTION must select PostgreSQL."));
    }
    let invalid =
        DatabaseUrlError("DB_* must identify an explicit PostgreSQL user, host, and database.");
    let mut url = Url::parse("postgres://localhost/").map_err(|_| invalid)?;
    if let Some(host) = env.get::<String>("DB_HOST") {
        let host = match host.parse::<IpAddr>() {
            Ok(IpAddr::V6(address)) => format!("[{address}]"),
            _ => host,
        };
        url.set_host(Some(&host)).map_err(|_| invalid)?;
    }
    if env.get::<String>("DB_PORT").is_some() {
        url.set_port(Some(env.get("DB_PORT").ok_or(invalid)?))
            .map_err(|_| invalid)?;
    }
    url.set_username(&env.get::<String>("DB_USERNAME").ok_or(invalid)?)
        .map_err(|_| invalid)?;
    url.set_password(env.get::<String>("DB_PASSWORD").as_deref())
        .map_err(|_| invalid)?;
    url.set_path(&format!(
        "/{}",
        env.get::<String>("DB_DATABASE").ok_or(invalid)?
    ));
    validate_url(url.as_str(), false)
}
