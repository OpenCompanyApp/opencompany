//! Typed failures for the app's run retry classifier. Errors deliberately avoid printing
//! request URLs, headers, prompts, raw provider messages or response bodies.

use reqwest::{StatusCode, header::HeaderMap};
use serde_json::Value;
use std::time::{Duration, SystemTime};
use thiserror::Error;

/// Redacted error exposed to the runtime. HTTP status and retry delay are safe to log.
#[derive(Debug, Error)]
pub enum AiError {
    #[error("AI provider rate limited the request")]
    RateLimited { retry_after: Option<Duration> },
    #[error("AI provider is unavailable")]
    Overloaded { retry_after: Option<Duration> },
    #[error("AI provider authentication or authorization failed")]
    Auth,
    #[error("AI provider context window exceeded")]
    ContextLength,
    #[error("invalid AI request: {0}")]
    InvalidRequest(&'static str),
    #[error("AI provider network failure")]
    Network,
    #[error("AI provider request timed out")]
    Timeout,
    #[error("AI provider stream ended before turn completion")]
    Interrupted,
    #[error("invalid AI provider response: {0}")]
    Protocol(&'static str),
    #[error("AI provider returned HTTP {0}")]
    Http(StatusCode),
}

impl AiError {
    /// Whether a new attempt can succeed without changing the request.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::RateLimited { .. }
                | Self::Overloaded { .. }
                | Self::Network
                | Self::Timeout
                | Self::Interrupted
        )
    }

    /// Provider-advised wait duration, where sent and applicable.
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::RateLimited { retry_after } | Self::Overloaded { retry_after } => *retry_after,
            _ => None,
        }
    }

    pub(crate) fn transport(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else if error.is_builder() {
            Self::InvalidRequest("invalid URL, headers or body")
        } else if error.is_decode() {
            Self::Protocol("invalid JSON")
        } else {
            Self::Network
        }
    }

    /// Classify HTTP and application errors using only the parts of the error envelope
    /// that affect retries. A provider can report errors inside a successful HTTP stream.
    pub(crate) fn provider(
        status: Option<StatusCode>,
        headers: Option<&HeaderMap>,
        payload: &Value,
    ) -> Self {
        let detail = payload.get("error").unwrap_or(payload);
        let tag = ["code", "type", "status"]
            .iter()
            .filter_map(|key| detail[key].as_str())
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        let message = detail
            .as_str()
            .or_else(|| detail["message"].as_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let numeric_status = detail["code"]
            .as_u64()
            .and_then(|code| u16::try_from(code).ok())
            .and_then(|code| StatusCode::from_u16(code).ok());
        let status = status.or(numeric_status);
        let retry_after = headers
            .and_then(retry_after)
            .or_else(|| detail["retry_after"].as_u64().map(Duration::from_secs));
        if matches!(status.map(|code| code.as_u16()), Some(401 | 403))
            || contains_any(
                &tag,
                &[
                    "auth",
                    "permission",
                    "api_key",
                    "forbidden",
                    "unauthenticated",
                ],
            )
        {
            Self::Auth
        } else if status == Some(StatusCode::TOO_MANY_REQUESTS)
            || contains_any(
                &tag,
                &["rate_limit", "resource_exhausted", "too_many_requests"],
            )
        {
            Self::RateLimited { retry_after }
        } else if status.is_some_and(|code| code.is_server_error())
            || contains_any(
                &tag,
                &[
                    "overloaded",
                    "server_error",
                    "api_error",
                    "unavailable",
                    "internal",
                ],
            )
        {
            Self::Overloaded { retry_after }
        } else if contains_any(&tag, &["context_length", "context_window", "max_context"])
            || contains_any(
                &message,
                &[
                    "maximum context length",
                    "context window",
                    "prompt is too long",
                    "input is too long",
                    "input token count exceeds",
                ],
            )
        {
            Self::ContextLength
        } else if matches!(
            status.map(|code| code.as_u16()),
            Some(400 | 404 | 413 | 422)
        ) || contains_any(
            &tag,
            &[
                "invalid_request",
                "invalid_argument",
                "unprocessable",
                "not_found",
            ],
        ) {
            Self::InvalidRequest("provider rejected the request")
        } else if status == Some(StatusCode::REQUEST_TIMEOUT) {
            Self::Timeout
        } else {
            status.map_or(Self::Protocol("provider reported an error"), Self::Http)
        }
    }
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    if let Some(milliseconds) = headers
        .get("retry-after-ms")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
    {
        return Some(Duration::from_millis(milliseconds));
    }
    let value = headers.get("retry-after")?.to_str().ok()?;
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let until = httpdate::parse_http_date(value).ok()?;
    Some(until.duration_since(SystemTime::now()).unwrap_or_default())
}
