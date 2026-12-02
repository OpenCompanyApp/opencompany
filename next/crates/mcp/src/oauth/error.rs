//! Why an OAuth 2.1 flow failed.
//!
//! Like [`Error`](crate::Error), an [`OAuthError`] is a category. `rmcp` describes the same
//! failures with free text that can quote a URL, a response body or a header, so none
//! of that text is kept; `from_auth` is the one place it is read.

use rmcp::transport::auth::AuthError;

/// A failure in the OAuth 2.1 flow that is not a network failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum OAuthError {
    /// The flow needs the user: there are no usable credentials, the token expired and
    /// cannot be refreshed, or the refresh token was rejected.
    #[error("authorization is required")]
    AuthorizationRequired,

    /// The authorization server (or the user's browser) answered with something the
    /// flow cannot continue from: a callback without a code, an invalid grant, an
    /// unacceptable response type.
    #[error("authorization failed")]
    AuthorizationFailed,

    /// The callback named a state this instance never issued, no longer holds, or
    /// already used.
    #[error("the authorization state is unknown, expired or already used")]
    UnknownAuthorizationState,

    /// No usable client identity: the authorization server publishes no registration
    /// endpoint, refused the registration, and no admin-entered credentials apply.
    #[error("no client identity is available for this authorization server")]
    RegistrationFailed,

    /// The token endpoint refused the code exchange.
    #[error("the authorization code could not be exchanged for a token")]
    TokenExchangeFailed,

    /// A refresh failed for a reason other than a rejected refresh token. A caller
    /// may retry this.
    #[error("the access token could not be refreshed")]
    TokenRefreshFailed,

    /// The authorization server definitively rejected the refresh token. The user
    /// has to authorize again.
    #[error("the refresh token was rejected; authorization is required again")]
    TokenRefreshRejected,

    /// Protected resource metadata or authorization server metadata could not be
    /// found, or no advertised authorization server published usable metadata.
    #[error("the server publishes no usable OAuth metadata")]
    DiscoveryFailed,

    /// Metadata was found but is unusable: an issuer mismatch, a protected resource
    /// that does not match, a malformed endpoint, an unsupported token type.
    #[error("the server's OAuth metadata is unusable")]
    InvalidServerMetadata,

    /// The authorization server does not advertise the S256 PKCE method this client
    /// requires.
    #[error("the authorization server does not support PKCE with S256")]
    PkceUnsupported,

    /// No OAuth support was detected at all.
    #[error("the server has no authorization support")]
    NoAuthorizationSupport,

    /// The application's token or authorization-state store failed. The store logs
    /// its own reason; none of it reaches here.
    #[error("the credential store failed")]
    StoreFailed,

    /// A redirect chain went on longer than allowed, or left the origin.
    #[error("the authorization server redirected too many times")]
    RedirectLoop,

    /// OAuth was configured for a server but no [`OAuth`](crate::OAuth) instance was
    /// given to the [`Client`](crate::Client).
    #[error("OAuth authentication was requested but no OAuth flow is configured")]
    NotConfigured,

    /// A failure inside this crate or inside `rmcp` that no other variant describes.
    #[error("internal OAuth error")]
    Internal,
}

impl OAuthError {
    /// Maps an `rmcp` auth failure, keeping its category and dropping its text.
    pub(crate) fn from_auth(error: &AuthError) -> Self {
        use rmcp::transport::auth::AuthError as Auth;
        match error {
            Auth::AuthorizationRequired | Auth::TokenExpired => OAuthError::AuthorizationRequired,
            Auth::AuthorizationFailed(_) | Auth::InvalidScope(_) => OAuthError::AuthorizationFailed,
            Auth::TokenExchangeFailed(_) => OAuthError::TokenExchangeFailed,
            Auth::TokenRefreshFailed(_) => OAuthError::TokenRefreshFailed,
            Auth::TokenRefreshRejected(_) => OAuthError::TokenRefreshRejected,
            Auth::CredentialStoreError(_) => OAuthError::StoreFailed,
            Auth::DiscoveryRequestFailed { .. } => OAuthError::DiscoveryFailed,
            Auth::AuthorizationServersUnavailable { .. } => OAuthError::DiscoveryFailed,
            Auth::ProtectedResourceMetadataInvalid { .. }
            | Auth::MetadataError(_)
            | Auth::OAuthError(_)
            | Auth::UrlError(_)
            | Auth::InvalidTokenType(_) => OAuthError::InvalidServerMetadata,
            Auth::AuthorizationServerMismatch { .. }
            | Auth::AuthorizationServerMissingIssuer { .. } => OAuthError::InvalidServerMetadata,
            Auth::PkceUnsupported => OAuthError::PkceUnsupported,
            Auth::NoAuthorizationSupport => OAuthError::NoAuthorizationSupport,
            Auth::RegistrationFailed(_) => OAuthError::RegistrationFailed,
            Auth::InsufficientScope { .. } => OAuthError::AuthorizationFailed,
            Auth::ClientCredentialsError(_) => OAuthError::AuthorizationFailed,
            // The one string rmcp reports for an expected condition: the callback's
            // state was not found in the state store. An OAuth test pins it.
            Auth::InternalError(detail) if detail.contains("state not found") => {
                OAuthError::UnknownAuthorizationState
            }
            Auth::InternalError(_) => OAuthError::Internal,
            _ => OAuthError::Internal,
        }
    }

    /// The `rmcp` failure a store adapter reports for a [`OAuthError::StoreFailed`].
    pub(crate) fn store_failed_auth() -> AuthError {
        AuthError::CredentialStoreError("credential store failed".to_owned())
    }
}
