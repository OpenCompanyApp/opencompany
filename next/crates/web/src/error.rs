//! Errors of the web runtime.
//!
//! The PHP runtime had two exception types and the distinction is the whole
//! fallback contract: a plain provider failure lets the manager try the next
//! provider, a permanent one stops the chain because no other provider could
//! succeed where this one failed (a URL the workspace blocks, a 404, a section
//! that does not exist). The messages are the PHP messages, because the agent
//! tools return them verbatim and the usage log stores them.

/// Everything that can go wrong in a search or a fetch.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WebError {
    /// A provider attempt failed for a reason another provider may not hit:
    /// an HTTP error, invalid JSON, a missing key, a network failure. The
    /// manager records it and moves on to the next provider.
    #[error("{0}")]
    Provider(String),
    /// A failure that is about the request, not the provider: the workspace
    /// policy blocks the URL, the page does not exist, or a requested section
    /// is missing. The manager records it and stops.
    #[error("{0}")]
    Permanent(String),
}

impl WebError {
    /// A provider failure carrying `message`.
    pub fn provider(message: impl Into<String>) -> Self {
        WebError::Provider(message.into())
    }

    /// A permanent failure carrying `message`.
    pub fn permanent(message: impl Into<String>) -> Self {
        WebError::Permanent(message.into())
    }

    /// `true` when no fallback to another provider is allowed.
    pub fn is_permanent(&self) -> bool {
        matches!(self, WebError::Permanent(_))
    }

    /// The message, as the agent tools and the usage log show it.
    pub fn message(&self) -> &str {
        match self {
            WebError::Provider(message) | WebError::Permanent(message) => message,
        }
    }
}

impl From<net::Error> for WebError {
    /// A transport failure is a provider failure: the network policy refused
    /// the request, the host did not answer, or the body was too large.
    /// `net`'s messages name hosts and reasons, never a URL.
    fn from(error: net::Error) -> Self {
        WebError::Provider(error.to_string())
    }
}

/// `true` when the HTTP status is one no retry or other provider can fix.
///
/// Mirrors the PHP direct fetch: every 4xx except a timeout and a rate limit.
pub(crate) fn is_permanent_status(status: u16) -> bool {
    (400..500).contains(&status) && !matches!(status, 408 | 429)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_client_errors_are_permanent() {
        assert!(is_permanent_status(404));
        assert!(is_permanent_status(403));
        assert!(!is_permanent_status(408));
        assert!(!is_permanent_status(429));
        assert!(!is_permanent_status(500));
        assert!(!is_permanent_status(302));
    }
}
