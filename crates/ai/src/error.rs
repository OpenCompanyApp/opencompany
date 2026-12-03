//! Typed failures for the app's run retry classifier. Errors deliberately avoid printing
//! request URLs, headers, prompts, raw provider messages or response bodies.

use reqwest::{StatusCode, header::HeaderMap};
use serde_json::Value;
use std::time::{Duration, SystemTime};
use thiserror::Error;

/// Redacted error exposed to the runtime. HTTP status and retry delay are safe to log.
#[derive(Debug, Error)]
pub enum AiError {
    #[error("AI request refused by budget policy")]
    BudgetDenied,
    #[error("AI provider rate limited the request")]
    RateLimited { retry_after: Option<Duration> },
    #[error("AI provider is unavailable")]
    Overloaded { retry_after: Option<Duration> },
    #[error("AI provider authentication or authorization failed")]
    Auth,
    /// Credits, quota or a spend limit are exhausted. A retry cannot succeed until the
    /// account is topped up or its limits change, so this is not a rate limit.
    #[error("AI provider credits, quota or spend limit exhausted")]
    InsufficientCredits,
    /// The provider declined the request under its content policy. The credential is
    /// fine, so this must not be mistaken for an authorization failure.
    #[error("AI provider content policy blocked the request")]
    ContentFilter,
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

// Machine-readable kinds are matched as substrings of the lower-cased `code`, `type`,
// `status` and typed `error_type` fields. Message needles are only used where
// documented provider errors have no usable kind, such as Ollama's plain strings.
const CREDIT_TAGS: &[&str] = &[
    "insufficient_quota",
    "credit_balance",
    "spend_limit",
    "usage_limit",
    "billing_error",
    "payment_required",
    "current_quota",
    "insufficient_balance",
];
const CREDIT_MESSAGES: &[&str] = &[
    "exceeded your current quota",
    "credit balance",
    "insufficient balance",
    "insufficient_quota",
];
const POLICY_TAGS: &[&str] = &["content_policy", "refusal"];
const AUTH_TAGS: &[&str] = &[
    "auth",
    "permission",
    "api_key",
    "forbidden",
    "unauthenticated",
];
const AUTH_MESSAGES: &[&str] = &["api key not valid", "api key expired", "invalid api key"];
const RATE_TAGS: &[&str] = &["rate_limit", "resource_exhausted", "too_many_requests"];
const TIMEOUT_TAGS: &[&str] = &["timeout"];
const UNAVAILABLE_TAGS: &[&str] = &[
    "overloaded",
    "server_error",
    "api_error",
    "unavailable",
    "internal",
    "server",
];
const CONTEXT_TAGS: &[&str] = &["context_length", "context_window", "max_context"];
const CONTEXT_MESSAGES: &[&str] = &[
    "context length",
    "context window",
    "prompt is too long",
    "prompt too long",
    "input is too long",
    "maximum number of tokens",
    "token count exceeds",
];
const INVALID_TAGS: &[&str] = &[
    "invalid_request",
    "invalid_argument",
    "unprocessable",
    "not_found",
    "invalid_prompt",
];
const INVALID_MESSAGES: &[&str] = &["does not support", "not found", "not supported"];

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
    ///
    /// `payload` is the whole decoded body or stream record; the nested `error` object,
    /// when present, holds the kind. Invariant: billing and content-policy kinds are
    /// checked before the statuses they share (429 with rate limits, 403 with auth),
    /// and context overflow before the generic invalid-request bucket.
    pub(crate) fn provider(
        status: Option<StatusCode>,
        headers: Option<&HeaderMap>,
        payload: &Value,
    ) -> Self {
        let root = payload
            .get("error")
            .filter(|error| !error.is_null())
            .unwrap_or(payload);
        let mut tag = String::new();
        for value in [
            &root["code"],
            &root["type"],
            &root["status"],
            &root["error_type"],
            &root["metadata"]["error_type"],
            &root["details"]["error_code"],
            &payload["error_type"],
        ]
        .into_iter()
        .filter_map(Value::as_str)
        {
            tag.push_str(value);
            tag.push(' ');
        }
        let tag = tag.to_ascii_lowercase();
        // Some gateways nest the message next to the kind instead of inside it.
        let message = root
            .as_str()
            .or_else(|| root["message"].as_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let numeric_status = [&root["code"], &root["status"]]
            .into_iter()
            .filter_map(|value| value.as_u64())
            .find_map(|code| u16::try_from(code).ok())
            .and_then(|code| StatusCode::from_u16(code).ok());
        let status = status.or(numeric_status);
        let retry_after = headers
            .and_then(retry_after)
            .or_else(|| root["retry_after"].as_u64().map(Duration::from_secs));

        let status_code = status.map(|code| code.as_u16());
        if status_code == Some(402)
            || contains_any(&tag, CREDIT_TAGS)
            || contains_any(&message, CREDIT_MESSAGES)
        {
            Self::InsufficientCredits
        } else if contains_any(&tag, POLICY_TAGS) {
            Self::ContentFilter
        } else if matches!(status_code, Some(401 | 403))
            || contains_any(&tag, AUTH_TAGS)
            || contains_any(&message, AUTH_MESSAGES)
        {
            Self::Auth
        } else if status_code == Some(429) || contains_any(&tag, RATE_TAGS) {
            Self::RateLimited { retry_after }
        } else if contains_any(&tag, TIMEOUT_TAGS) {
            Self::Timeout
        } else if status.is_some_and(|code| code.is_server_error())
            || contains_any(&tag, UNAVAILABLE_TAGS)
        {
            Self::Overloaded { retry_after }
        } else if contains_any(&tag, CONTEXT_TAGS) || contains_any(&message, CONTEXT_MESSAGES) {
            Self::ContextLength
        } else if matches!(status_code, Some(400 | 404 | 413 | 422))
            || contains_any(&tag, INVALID_TAGS)
            || contains_any(&message, INVALID_MESSAGES)
        {
            Self::InvalidRequest("provider rejected the request")
        } else if status_code == Some(408) {
            Self::Timeout
        } else {
            status.map_or(Self::Protocol("provider reported an error"), Self::Http)
        }
    }
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

/// Provider-advised wait: OpenRouter's millisecond header first, then the standard
/// seconds or HTTP-date form, then Anthropic's unified limit header for 529 responses.
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    if let Some(milliseconds) = headers
        .get("retry-after-ms")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
    {
        return Some(Duration::from_millis(milliseconds));
    }
    let header = headers
        .get("retry-after")
        .or_else(|| headers.get("anthropic-ratelimit-unified-retry-after"))?;
    let value = header.to_str().ok()?;
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let until = httpdate::parse_http_date(value).ok()?;
    Some(until.duration_since(SystemTime::now()).unwrap_or_default())
}
