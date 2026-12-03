//! Typed view of Discord's rate limiting: the `X-RateLimit-*` bucket headers
//! on REST responses and the `retry_after` of a 429 body. Nothing here waits;
//! the caller's queue decides when to retry.

use std::time::Duration;

use http::HeaderMap;
use serde_json::Value;
use time::OffsetDateTime;

/// Which quota a limit belongs to, from `X-RateLimit-Scope` on a 429 response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateLimitScope {
    /// The bot's own per-route quota.
    User,
    /// The bot's quota across all routes.
    Global,
    /// A quota on the targeted resource, shared with everyone touching it.
    Shared,
}

/// One bucket's state as Discord last reported it. An adapter keeps the latest
/// state per bucket; it is a diagnostic aid, not a scheduler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RateLimit {
    /// Discord's identifier for the route family, when the route has one.
    pub bucket: Option<String>,
    pub limit: Option<u32>,
    pub remaining: Option<u32>,
    /// When the bucket resets, from the epoch seconds in `X-RateLimit-Reset`.
    pub reset_at: Option<OffsetDateTime>,
    /// Seconds until the reset, from `X-RateLimit-Reset-After`.
    pub reset_after: Option<Duration>,
    pub scope: Option<RateLimitScope>,
    /// Delay advertised by a 429, using the body before the headers.
    pub retry_after: Option<Duration>,
    /// Whether this was a global limit, reported in the headers or 429 body.
    pub global: bool,
}

impl RateLimit {
    /// Parse the headers of one response. `None` when Discord sent no
    /// rate-limit header at all. Unparseable values are left out rather than
    /// guessed.
    pub fn parse(headers: &HeaderMap) -> Option<Self> {
        let bucket = text(headers, "x-ratelimit-bucket");
        let limit = text(headers, "x-ratelimit-limit").and_then(|value| value.parse().ok());
        let remaining = text(headers, "x-ratelimit-remaining").and_then(|value| value.parse().ok());
        let reset_at = text(headers, "x-ratelimit-reset")
            .and_then(|value| seconds_str(&value))
            .and_then(|value| {
                OffsetDateTime::from_unix_timestamp_nanos(value.as_nanos() as i128).ok()
            });
        let reset_after =
            text(headers, "x-ratelimit-reset-after").and_then(|value| seconds_str(&value));
        let scope = match text(headers, "x-ratelimit-scope").as_deref() {
            Some("user") => Some(RateLimitScope::User),
            Some("global") => Some(RateLimitScope::Global),
            Some("shared") => Some(RateLimitScope::Shared),
            _ => None,
        };
        let global = scope == Some(RateLimitScope::Global)
            || text(headers, "x-ratelimit-global")
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"));
        let present = [
            bucket.is_some(),
            limit.is_some(),
            remaining.is_some(),
            reset_at.is_some(),
            reset_after.is_some(),
            scope.is_some(),
            global,
        ]
        .into_iter()
        .any(|present| present);
        present.then_some(Self {
            bucket,
            limit,
            remaining,
            reset_at,
            reset_after,
            scope,
            retry_after: None,
            global,
        })
    }

    /// Keep a typed observation even when a 429 includes only its JSON body.
    pub(super) fn from_429(headers: &HeaderMap, body: Option<&Value>) -> Self {
        let mut limit = Self::parse(headers).unwrap_or(Self {
            bucket: None,
            limit: None,
            remaining: None,
            reset_at: None,
            reset_after: None,
            scope: None,
            retry_after: None,
            global: false,
        });
        limit.retry_after = retry_after(headers, body);
        if limit.global || body.and_then(|body| body["global"].as_bool()) == Some(true) {
            limit.global = true;
            limit.scope = Some(RateLimitScope::Global);
        }
        limit
    }

    /// Whether the last response left no request in the bucket.
    pub fn exhausted(&self) -> bool {
        self.remaining == Some(0)
    }
}

/// How long to wait after a rate-limited response: the 429 body's
/// `retry_after` first, then `Retry-After`, then `X-RateLimit-Reset-After`.
/// `None` means Discord gave no delay and the caller picks its own backoff.
pub(super) fn retry_after(headers: &HeaderMap, body: Option<&Value>) -> Option<Duration> {
    body.and_then(|body| seconds(&body["retry_after"]))
        .or_else(|| retry_after_header(headers))
        .or_else(|| text(headers, "x-ratelimit-reset-after").and_then(|value| seconds_str(&value)))
}

/// Parse an explicit Retry-After independently of the routine bucket headers.
pub(super) fn retry_after_header(headers: &HeaderMap) -> Option<Duration> {
    text(headers, "retry-after").and_then(|value| seconds_str(&value))
}

/// A non-negative, finite number of seconds from a JSON body.
pub(super) fn seconds(value: &Value) -> Option<Duration> {
    duration(value.as_f64()?)
}

fn seconds_str(value: &str) -> Option<Duration> {
    duration(value.trim().parse::<f64>().ok()?)
}

/// Negative and non-finite values are not delays.
fn duration(seconds: f64) -> Option<Duration> {
    (seconds.is_finite() && seconds >= 0.0)
        .then(|| Duration::try_from_secs_f64(seconds).ok())
        .flatten()
}

fn text(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get(name)?.to_str().ok().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bucket_headers_and_prefers_the_body_delay() {
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-limit", "5".parse().unwrap());
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        headers.insert("x-ratelimit-reset-after", "1337.57".parse().unwrap());
        headers.insert("x-ratelimit-reset", "1796223601.25".parse().unwrap());
        headers.insert("x-ratelimit-bucket", "abcd1234".parse().unwrap());
        headers.insert("x-ratelimit-scope", "shared".parse().unwrap());
        headers.insert("retry-after", "2".parse().unwrap());
        let limit = RateLimit::parse(&headers).unwrap();
        assert_eq!(limit.bucket.as_deref(), Some("abcd1234"));
        assert_eq!((limit.limit, limit.remaining), (Some(5), Some(0)));
        let reset_at = OffsetDateTime::from_unix_timestamp(1_796_223_601).unwrap()
            + time::Duration::milliseconds(250);
        assert_eq!(limit.reset_at, Some(reset_at));
        assert_eq!(limit.scope, Some(RateLimitScope::Shared));
        assert!(limit.exhausted());
        assert_eq!(retry_after(&headers, None), Some(Duration::from_secs(2)));
        let body = serde_json::json!({ "retry_after": 1.25, "global": false });
        assert_eq!(
            retry_after(&headers, Some(&body)),
            Some(Duration::from_millis(1250))
        );
    }

    #[test]
    fn tolerates_missing_or_invalid_headers() {
        assert_eq!(RateLimit::parse(&HeaderMap::new()), None);
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-limit", "many".parse().unwrap());
        headers.insert("x-ratelimit-bucket", "".parse().unwrap());
        headers.insert("x-ratelimit-global", "TRUE".parse().unwrap());
        headers.insert("retry-after", "soon".parse().unwrap());
        let limit = RateLimit::parse(&headers).unwrap();
        assert_eq!((limit.limit, limit.remaining), (None, None));
        assert!(limit.global);
        assert_eq!(retry_after(&headers, None), None);
    }
}
