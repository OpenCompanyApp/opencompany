//! Shared authenticated connector transport for Teams and Google Chat. Errors
//! exclude response bodies, endpoint details and credential values.

use std::time::{Duration, SystemTime};

use crate::Error;

/// Build a bounded client. Credentials must stay on the selected origin.
pub(crate) fn client() -> Result<reqwest::Client, Error> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|_| Error::Transport)
}

/// Send once. Queue backoff, retry and delivery deduplication are app-owned.
pub(crate) async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response, Error> {
    let response = request.send().await.map_err(|_| Error::Transport)?;
    check_status(response.status(), response.headers(), SystemTime::now())?;
    Ok(response)
}

/// Parse the standard delay seconds and HTTP date forms of Retry-After.
pub(crate) fn check_status(
    status: http::StatusCode,
    headers: &http::HeaderMap,
    now: SystemTime,
) -> Result<(), Error> {
    if status.as_u16() == 429 {
        let retry_after = headers
            .get(http::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| {
                let value = value.trim();
                if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
                    value.parse().ok().map(Duration::from_secs)
                } else {
                    httpdate::parse_http_date(value)
                        .ok()
                        .map(|until| until.duration_since(now).unwrap_or_default())
                }
            });
        return Err(Error::RateLimited { retry_after });
    }
    if !status.is_success() {
        return Err(Error::Rejected {
            code: status.as_u16(),
        });
    }
    Ok(())
}

/// Reject unsafe action URLs rather than interpolating them into render syntax.
pub(crate) fn safe_web_url(value: &str) -> bool {
    !value
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace())
        && url::Url::parse(value).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

/// Read a nonempty string from a known JSON field or JSON pointer.
pub(crate) fn string(value: &serde_json::Value, pointer: &str) -> Option<String> {
    value
        .pointer(pointer)?
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Make the body hash fallback stable for retried equivalent JSON objects.
pub(crate) fn receipt_hash(payload: &serde_json::Value) -> Result<String, Error> {
    use sha2::{Digest, Sha256};
    let mut payload = payload.clone();
    payload.sort_all_objects();
    let bytes = serde_json::to_vec(&payload).map_err(|_| Error::Invalid("event payload"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// Build a JSON synchronous acknowledgement or authorized reply.
pub(crate) fn json_response(value: &serde_json::Value) -> Result<http::Response<Vec<u8>>, Error> {
    let body = serde_json::to_vec(value).map_err(|_| Error::InvalidResponse)?;
    http::Response::builder()
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(body)
        .map_err(|_| Error::InvalidResponse)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::{HeaderMap, HeaderValue, StatusCode, header::RETRY_AFTER};

    #[test]
    fn honors_both_retry_after_forms_and_rejects_bad_values() {
        let now = httpdate::parse_http_date("Wed, 21 Oct 2015 07:28:00 GMT").unwrap();
        for (header, seconds) in [
            ("12", Some(12)),
            ("Wed, 21 Oct 2015 07:28:06 GMT", Some(6)),
            ("Wed, 21 Oct 2015 07:27:59 GMT", Some(0)),
            ("+12", None),
            ("bad", None),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(RETRY_AFTER, HeaderValue::from_static(header));
            assert_eq!(
                check_status(StatusCode::TOO_MANY_REQUESTS, &headers, now),
                Err(Error::RateLimited {
                    retry_after: seconds.map(Duration::from_secs)
                })
            );
        }
        assert_eq!(
            check_status(StatusCode::TOO_MANY_REQUESTS, &HeaderMap::new(), now),
            Err(Error::RateLimited { retry_after: None })
        );
    }
}
