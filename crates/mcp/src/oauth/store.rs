//! Storage contracts for the OAuth flow.
//!
//! OAuth state outlives one request. An authorization starts in one HTTP request
//! (the user is sent to the authorization server), finishes in another (the
//! callback), and the token is then used and refreshed by queue workers and web
//! workers alike. So none of it lives in this crate: the application implements
//! [`TokenStore`] and [`AuthorizationStateStore`] on top of its vault and database.
//!
//! Two things are stored, and both hold secrets:
//!
//! * a [`StoredToken`] per server: the access token, the refresh token, and the
//!   client identity they belong to. It is plain serialisable data so the
//!   application can encrypt it the way it encrypts every other credential. Its
//!   `Debug` output is redacted.
//! * a [`PendingAuthorization`] per authorization attempt, keyed by the `state`
//!   parameter the callback carries back: the PKCE verifier without which the
//!   authorization code is useless, and the context needed to finish the exchange in
//!   another process. Its `Debug` output is redacted too.
//!
//! The application owns expiry: a pending authorization should be dropped after a
//! few minutes ([`PendingAuthorization::created_at`]), and a token lives until the
//! server rejects it.
//!
//! Two in-memory stores are provided for tests and single-process tools. They lose
//! everything when the process ends, which is exactly what production must not do.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oauth2::basic::BasicTokenType;
use oauth2::{
    AccessToken, CsrfToken, PkceCodeVerifier, RefreshToken, Scope, StandardTokenResponse,
    TokenResponse,
};
use rmcp::transport::auth::{
    AuthError, CredentialRefreshGuard, CredentialStore, StateStore, StoredAuthorizationState,
    StoredCredentials, VendorExtraTokenFields,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;
use url::Url;

use crate::error::Error;
use crate::oauth::OAuthError;

/// The token and client identity one server authorized.
///
/// A token with an access token is used for requests and refreshed when it runs
/// out. A token without one records only the client identity: a client that was
/// registered (dynamically or through a metadata document) whose user has not
/// finished authorizing yet, so the next attempt reuses the registration.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredToken {
    /// The client identifier the authorization server issued or accepted.
    pub client_id: String,
    /// The client secret the authorization server issued at registration, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    /// The access token. `None` until the user has authorized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The refresh token, when the server issued one.
    pub refresh_token: Option<String>,
    /// Lifetime of the access token in seconds, when the server stated it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<u64>,
    /// When the access token was received, as seconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received_at: Option<u64>,
    /// The scopes that were granted.
    #[serde(default)]
    pub scopes: Vec<String>,
    /// The authorization server that issued the token: its issuer, or its token
    /// endpoint when its metadata names no issuer. A token is not reused or refreshed
    /// with a different server, or when none is recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    /// Every other member of the token response, kept so a refresh round-trips
    /// exactly what the server sent.
    #[serde(default)]
    pub extra: BTreeMap<String, Value>,
}

impl std::fmt::Debug for StoredToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredToken")
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "access_token",
                &self.access_token.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .field("expires_in", &self.expires_in)
            .field("received_at", &self.received_at)
            .field("scopes", &self.scopes)
            .field("issuer", &self.issuer)
            .finish_non_exhaustive()
    }
}

impl StoredToken {
    /// A token that records a client identity and nothing else.
    pub fn registration(client_id: impl Into<String>, client_secret: Option<String>) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret,
            access_token: None,
            refresh_token: None,
            expires_in: None,
            received_at: None,
            scopes: Vec::new(),
            issuer: None,
            extra: BTreeMap::new(),
        }
    }

    /// `true` when there is an access token to send.
    pub fn is_authorized(&self) -> bool {
        self.access_token.is_some()
    }

    /// The stored token as `rmcp` keeps credentials.
    ///
    /// # Errors
    ///
    /// [`OAuthError::InvalidServerMetadata`] when the stored token type is not
    /// `Bearer`: this client only knows how to send bearer tokens.
    pub(crate) fn to_credentials(&self) -> Result<StoredCredentials, OAuthError> {
        let token_response = match &self.access_token {
            Some(access_token) => {
                let mut extra = VendorExtraTokenFields::default();
                extra.0 = self.extra.clone().into_iter().collect();
                let mut response = StandardTokenResponse::new(
                    AccessToken::new(access_token.clone()),
                    BasicTokenType::Bearer,
                    extra,
                );
                response.set_refresh_token(self.refresh_token.clone().map(RefreshToken::new));
                // `oauth2` keeps whole seconds.
                response.set_expires_in(self.expires_in.map(Duration::from_secs).as_ref());
                let scopes = self.scopes.iter().cloned().map(Scope::new).collect();
                response.set_scopes(Some(scopes));
                Some(response)
            }
            None => None,
        };
        Ok(StoredCredentials::new(
            self.client_id.clone(),
            token_response,
            self.scopes.clone(),
            self.received_at,
        )
        .with_issuer(self.issuer.clone()))
    }

    /// Captures what `rmcp` stored after an exchange or a refresh.
    pub(crate) fn from_credentials(credentials: &StoredCredentials) -> Result<Self, OAuthError> {
        let (access_token, refresh_token, expires_in, extra) = match &credentials.token_response {
            Some(response) => {
                if *response.token_type() != BasicTokenType::Bearer {
                    // The wire type is case-insensitive; anything but a bearer token
                    // cannot be sent as one.
                    return Err(OAuthError::InvalidServerMetadata);
                }
                (
                    Some(response.access_token().secret().clone()),
                    response.refresh_token().map(|token| token.secret().clone()),
                    response.expires_in().map(|lifetime| lifetime.as_secs()),
                    response
                        .extra_fields()
                        .0
                        .clone()
                        .into_iter()
                        .collect::<BTreeMap<String, Value>>(),
                )
            }
            None => (None, None, None, BTreeMap::new()),
        };
        Ok(Self {
            client_id: credentials.client_id.clone(),
            // A secret issued at registration is kept through the exchange by the
            // caller; `rmcp` does not carry it in the credentials.
            client_secret: None,
            access_token,
            refresh_token,
            expires_in,
            received_at: credentials.token_received_at,
            scopes: credentials.granted_scopes.clone(),
            issuer: credentials.issuer.clone(),
            extra,
        })
    }
}

/// An authorization that was started and is waiting for the user's callback.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingAuthorization {
    /// The MCP server (the resource) the token is for.
    pub server: String,
    /// The client identity the authorization was requested for.
    pub client_id: String,
    /// The client secret that goes with it, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    /// The callback URL the authorization server was told to return to.
    pub redirect_uri: String,
    /// The `state` the callback must carry back.
    pub csrf_token: String,
    /// The PKCE verifier that pairs with the challenge in the authorization URL.
    pub pkce_verifier: String,
    /// The issuer the callback's `iss` must name, when metadata gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_issuer: Option<String>,
    /// Whether a callback without that `iss` is refused.
    pub require_issuer: bool,
    /// The token endpoint the authorization was started for. The code is exchanged
    /// there and nowhere else, so an attempt without one cannot be finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_endpoint: Option<String>,
    /// The scopes that were requested.
    #[serde(default)]
    pub requested_scopes: Vec<String>,
    /// When the authorization was started, as seconds since the Unix epoch.
    pub created_at: u64,
}

impl std::fmt::Debug for PendingAuthorization {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The server URL can carry a token in its query; the verifier is a secret.
        f.debug_struct("PendingAuthorization")
            .field("client_id", &self.client_id)
            .field("redirect_uri", &self.redirect_uri)
            .field("created_at", &self.created_at)
            .finish_non_exhaustive()
    }
}

impl PendingAuthorization {
    /// How long an authorization may wait for its callback before the application
    /// should drop it. An authorization code itself lives about this long.
    pub const MAX_AGE: Duration = Duration::from_secs(60 * 10);

    /// `true` once the authorization has waited longer than [`Self::MAX_AGE`].
    pub fn is_expired(&self, now_epoch_secs: u64) -> bool {
        now_epoch_secs.saturating_sub(self.created_at) > Self::MAX_AGE.as_secs()
    }

    /// The state as `rmcp` stored it, for the exchange to read back.
    ///
    /// Invariant: every field `rmcp` saved comes back. It compares the issuer and
    /// the token endpoint with the server it is about to send the code to, and
    /// refuses a state that lost them.
    pub(crate) fn to_state(&self) -> StoredAuthorizationState {
        let mut state = StoredAuthorizationState::new_with_expected_issuer(
            &PkceCodeVerifier::new(self.pkce_verifier.clone()),
            &CsrfToken::new(self.csrf_token.clone()),
            self.expected_issuer.clone(),
            self.require_issuer,
        )
        .with_requested_scopes(self.requested_scopes.clone())
        .with_token_endpoint(self.token_endpoint.clone())
        .with_redirect_uri(self.redirect_uri.clone());
        state.created_at = self.created_at;
        state
    }

    /// Captures what `rmcp` stored when it built the authorization URL.
    pub(crate) fn new(
        server: &Url,
        client_id: &str,
        client_secret: Option<&str>,
        redirect_uri: &str,
        state: &StoredAuthorizationState,
    ) -> Self {
        Self {
            server: server.to_string(),
            client_id: client_id.to_owned(),
            client_secret: client_secret.map(str::to_owned),
            redirect_uri: redirect_uri.to_owned(),
            csrf_token: state.csrf_token.clone(),
            pkce_verifier: state.pkce_verifier.clone(),
            expected_issuer: state.expected_issuer.clone(),
            require_issuer: state.require_issuer,
            token_endpoint: state.token_endpoint.clone(),
            requested_scopes: state.requested_scopes.clone(),
            created_at: state.created_at,
        }
    }
}

/// Where each server's token lives.
///
/// Implement it on the vault: a token is a credential like any other, and the
/// application decides how it is encrypted, keyed and audited. Every method is
/// keyed by the server's URL as the URL parser normalised it.
///
/// Return [`OAuthError::StoreFailed`] through [`Error`] for a storage failure; the
/// store logs its own reason, and nothing about it reaches a user or a log through
/// this crate.
#[async_trait]
pub trait TokenStore: Send + Sync {
    /// The token stored for `server`, when there is one.
    async fn load(&self, server: &Url) -> Result<Option<StoredToken>, Error>;

    /// Stores or replaces the token for `server`.
    async fn save(&self, server: &Url, token: &StoredToken) -> Result<(), Error>;

    /// Forgets the token for `server`.
    async fn clear(&self, server: &Url) -> Result<(), Error>;

    /// Coordinates a refresh among processes that share the store. Hold a lock
    /// for as long as the returned guard lives and `rmcp` runs the refresh and
    /// its save inside it. Without it two workers can refresh one token at once,
    /// and the second refresh is rejected as a reused refresh token. The default
    /// does not coordinate.
    async fn refresh_guard(&self, server: &Url) -> Result<Option<CredentialRefreshGuard>, Error> {
        let _ = server;
        Ok(None)
    }
}

/// Where each authorization waiting for its callback lives.
///
/// Implement it on the database or cache: a pending authorization is created in
/// the request that starts the flow and read in the request that receives the
/// callback, which may be another process. Key entries by the `state` parameter
/// and drop them after [`PendingAuthorization::MAX_AGE`].
#[async_trait]
pub trait AuthorizationStateStore: Send + Sync {
    /// Stores a pending authorization under its `state`.
    async fn save(&self, state: &str, pending: &PendingAuthorization) -> Result<(), Error>;

    /// The pending authorization stored under `state`, when there is one.
    async fn load(&self, state: &str) -> Result<Option<PendingAuthorization>, Error>;

    /// Forgets the pending authorization under `state`.
    async fn delete(&self, state: &str) -> Result<(), Error>;
}

/// An in-memory [`TokenStore`]. For tests and single-process tools.
#[derive(Debug, Default)]
pub struct InMemoryTokenStore {
    tokens: Mutex<BTreeMap<String, StoredToken>>,
}

impl InMemoryTokenStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// A shared, reference-counted store, ready to hand to [`OAuth`](crate::OAuth).
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::new())
    }
}

#[async_trait]
impl TokenStore for InMemoryTokenStore {
    async fn load(&self, server: &Url) -> Result<Option<StoredToken>, Error> {
        Ok(self.tokens.lock().await.get(server.as_str()).cloned())
    }

    async fn save(&self, server: &Url, token: &StoredToken) -> Result<(), Error> {
        self.tokens
            .lock()
            .await
            .insert(server.as_str().to_owned(), token.clone());
        Ok(())
    }

    async fn clear(&self, server: &Url) -> Result<(), Error> {
        self.tokens.lock().await.remove(server.as_str());
        Ok(())
    }
}

/// An in-memory [`AuthorizationStateStore`]. For tests and single-process tools.
#[derive(Debug, Default)]
pub struct InMemoryAuthorizationStateStore {
    pending: Mutex<BTreeMap<String, PendingAuthorization>>,
}

impl InMemoryAuthorizationStateStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// A shared, reference-counted store, ready to hand to [`OAuth`](crate::OAuth).
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::new())
    }
}

#[async_trait]
impl AuthorizationStateStore for InMemoryAuthorizationStateStore {
    async fn save(&self, state: &str, pending: &PendingAuthorization) -> Result<(), Error> {
        self.pending
            .lock()
            .await
            .insert(state.to_owned(), pending.clone());
        Ok(())
    }

    async fn load(&self, state: &str) -> Result<Option<PendingAuthorization>, Error> {
        Ok(self.pending.lock().await.get(state).cloned())
    }

    async fn delete(&self, state: &str) -> Result<(), Error> {
        self.pending.lock().await.remove(state);
        Ok(())
    }
}

/// The failure a store adapter reports to `rmcp` for anything the store returned.
pub(crate) fn store_failed() -> AuthError {
    OAuthError::store_failed_auth()
}

/// [`rmcp`'s credential store](CredentialStore) over an application's [`TokenStore`],
/// for one server.
pub(crate) struct CredentialStoreAdapter {
    store: Arc<dyn TokenStore>,
    server: Url,
    /// The client secret the flow that owns this adapter authenticates with.
    client_secret: Option<String>,
}

impl CredentialStoreAdapter {
    pub(crate) fn new(
        store: Arc<dyn TokenStore>,
        server: &Url,
        client_secret: Option<&str>,
    ) -> Self {
        Self {
            store,
            server: server.clone(),
            client_secret: client_secret.map(str::to_owned),
        }
    }
}

#[async_trait]
impl CredentialStore for CredentialStoreAdapter {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        let token = self
            .store
            .load(&self.server)
            .await
            .map_err(|_| store_failed())?;
        token
            .map(|token| token.to_credentials())
            .transpose()
            .map_err(AuthError::from)
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        let mut token = StoredToken::from_credentials(&credentials).map_err(AuthError::from)?;
        // Invariant: the client secret is never dropped by a save. `rmcp`'s
        // credentials do not carry it, so it comes from the flow that owns this
        // adapter, or else from the registration the store already holds; without
        // it a later refresh could not authenticate a confidential client.
        token.client_secret = match &self.client_secret {
            Some(secret) => Some(secret.clone()),
            None => self
                .store
                .load(&self.server)
                .await
                .map_err(|_| store_failed())?
                .and_then(|existing| existing.client_secret),
        };
        self.store
            .save(&self.server, &token)
            .await
            .map_err(|_| store_failed())
    }

    async fn clear(&self) -> Result<(), AuthError> {
        self.store
            .clear(&self.server)
            .await
            .map_err(|_| store_failed())
    }

    async fn acquire_refresh_guard(&self) -> Result<Option<CredentialRefreshGuard>, AuthError> {
        self.store
            .refresh_guard(&self.server)
            .await
            .map_err(|_| store_failed())
    }
}

impl From<OAuthError> for AuthError {
    fn from(error: OAuthError) -> Self {
        match error {
            OAuthError::AuthorizationRequired => AuthError::AuthorizationRequired,
            OAuthError::AuthorizationFailed => AuthError::AuthorizationFailed(String::new()),
            OAuthError::TokenExchangeFailed => AuthError::TokenExchangeFailed(String::new()),
            OAuthError::TokenRefreshFailed => AuthError::TokenRefreshFailed(String::new()),
            OAuthError::TokenRefreshRejected => AuthError::TokenRefreshRejected(String::new()),
            OAuthError::InvalidServerMetadata => AuthError::MetadataError(String::new()),
            OAuthError::PkceUnsupported => AuthError::PkceUnsupported,
            OAuthError::NoAuthorizationSupport => AuthError::NoAuthorizationSupport,
            OAuthError::RegistrationFailed => AuthError::RegistrationFailed(String::new()),
            _ => store_failed(),
        }
    }
}

/// [`rmcp`'s state store](StateStore) over an application's
/// [`AuthorizationStateStore`], for one authorization attempt.
///
/// While an authorization is being started it *records*: every state `rmcp` saves is
/// combined with the attempt's context into a [`PendingAuthorization`]. While the
/// callback is being handled it *replays*: the one pending authorization the
/// callback named is handed back to `rmcp` when it asks for its state.
pub(crate) struct StateStoreAdapter {
    store: Arc<dyn AuthorizationStateStore>,
    recording: Option<RecordingContext>,
    replaying: Option<PendingAuthorization>,
}

/// What a state needs besides itself to become a pending authorization.
struct RecordingContext {
    server: Url,
    client_id: String,
    client_secret: Option<String>,
    redirect_uri: String,
}

impl StateStoreAdapter {
    /// An adapter for starting an authorization.
    pub(crate) fn recording(
        store: Arc<dyn AuthorizationStateStore>,
        server: &Url,
        client_id: &str,
        client_secret: Option<&str>,
        redirect_uri: &str,
    ) -> Self {
        Self {
            store,
            recording: Some(RecordingContext {
                server: server.clone(),
                client_id: client_id.to_owned(),
                client_secret: client_secret.map(str::to_owned),
                redirect_uri: redirect_uri.to_owned(),
            }),
            replaying: None,
        }
    }

    /// An adapter for finishing the authorization `pending`.
    pub(crate) fn replaying(
        store: Arc<dyn AuthorizationStateStore>,
        pending: PendingAuthorization,
    ) -> Self {
        Self {
            store,
            recording: None,
            replaying: Some(pending),
        }
    }
}

#[async_trait]
impl StateStore for StateStoreAdapter {
    async fn save(
        &self,
        csrf_token: &str,
        state: StoredAuthorizationState,
    ) -> Result<(), AuthError> {
        let Some(context) = &self.recording else {
            return Err(store_failed());
        };
        self.store
            .save(
                csrf_token,
                &PendingAuthorization::new(
                    &context.server,
                    &context.client_id,
                    context.client_secret.as_deref(),
                    &context.redirect_uri,
                    &state,
                ),
            )
            .await
            .map_err(|_| store_failed())
    }

    async fn load(&self, csrf_token: &str) -> Result<Option<StoredAuthorizationState>, AuthError> {
        match (&self.replaying, &self.recording) {
            (Some(pending), _) if pending.csrf_token == csrf_token => Ok(Some(pending.to_state())),
            (Some(_), _) => Ok(None),
            (None, Some(_)) => self
                .store
                .load(csrf_token)
                .await
                .map(|pending| pending.map(|pending| pending.to_state()))
                .map_err(|_| store_failed()),
            (None, None) => Err(store_failed()),
        }
    }

    async fn delete(&self, csrf_token: &str) -> Result<(), AuthError> {
        self.store
            .delete(csrf_token)
            .await
            .map_err(|_| store_failed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credentials() -> StoredCredentials {
        let mut response = StandardTokenResponse::new(
            AccessToken::new("access-1".to_owned()),
            BasicTokenType::Bearer,
            VendorExtraTokenFields::default(),
        );
        response.set_refresh_token(Some(RefreshToken::new("refresh-1".to_owned())));
        response.set_expires_in(Some(&Duration::from_secs(3600)));
        response.set_scopes(Some(vec![Scope::new("mcp:tools".to_owned())]));
        let mut extra = VendorExtraTokenFields::default();
        extra.0 = [("tenant".to_owned(), Value::String("acme".to_owned()))]
            .into_iter()
            .collect();
        response.set_extra_fields(extra);
        StoredCredentials::new(
            "client-1".to_owned(),
            Some(response),
            vec!["mcp:tools".to_owned()],
            Some(1_700_000_000),
        )
        .with_issuer(Some("https://as.example".to_owned()))
    }

    #[test]
    fn a_token_round_trips_through_the_rmcp_credentials() {
        let token = StoredToken::from_credentials(&credentials()).expect("a bearer token");

        assert_eq!(token.access_token.as_deref(), Some("access-1"));
        assert_eq!(token.refresh_token.as_deref(), Some("refresh-1"));
        assert_eq!(token.expires_in, Some(3600));
        assert_eq!(
            token.extra.get("tenant"),
            Some(&Value::String("acme".to_owned()))
        );
        assert!(token.is_authorized());

        let back = token.to_credentials().expect("a bearer token");
        let response = back.token_response.expect("a token response");
        assert_eq!(response.access_token().secret(), "access-1");
        assert_eq!(response.expires_in(), Some(Duration::from_secs(3600)));
        assert_eq!(
            response.extra_fields().0.get("tenant"),
            Some(&Value::String("acme".to_owned()))
        );
        assert_eq!(back.issuer.as_deref(), Some("https://as.example"));
    }

    #[test]
    fn a_registration_is_not_authorization() {
        let token = StoredToken::registration("client-1", Some("secret-1".to_owned()));

        assert!(!token.is_authorized());
        let back = token.to_credentials().expect("no token to refuse");
        assert!(back.token_response.is_none());
        assert_eq!(back.client_id, "client-1");
    }

    #[test]
    fn debug_output_never_shows_a_token() {
        let token = StoredToken::from_credentials(&credentials()).expect("a bearer token");
        let pending = PendingAuthorization {
            server: "https://mcp.example/mcp?token=server-secret".to_owned(),
            client_id: "client-1".to_owned(),
            client_secret: Some("secret-1".to_owned()),
            redirect_uri: "https://app.example/callback".to_owned(),
            csrf_token: "csrf".to_owned(),
            pkce_verifier: "verifier-secret".to_owned(),
            expected_issuer: None,
            require_issuer: false,
            token_endpoint: None,
            requested_scopes: vec![],
            created_at: 0,
        };
        let text = format!("{token:?} {pending:?}");

        for secret in [
            "access-1",
            "refresh-1",
            "secret-1",
            "verifier-secret",
            "server-secret",
        ] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
    }

    /// The application stores a pending authorization as JSON. Whatever `rmcp`
    /// saved must come back unchanged, or it refuses to exchange the code.
    #[test]
    fn a_pending_authorization_returns_the_state_rmcp_saved() {
        let mut state = StoredAuthorizationState::new_with_expected_issuer(
            &PkceCodeVerifier::new("verifier-1".to_owned()),
            &CsrfToken::new("csrf-1".to_owned()),
            Some("https://as.example".to_owned()),
            true,
        )
        .with_requested_scopes(vec!["mcp:tools".to_owned()])
        .with_token_endpoint(Some("https://as.example/token".to_owned()))
        .with_redirect_uri("https://app.example/callback");
        state.created_at = 1_000;
        let server = Url::parse("https://mcp.example/mcp").expect("a URL");
        let pending = PendingAuthorization::new(
            &server,
            "client-1",
            None,
            "https://app.example/callback",
            &state,
        );

        let stored = serde_json::to_string(&pending).expect("JSON");
        let loaded: PendingAuthorization = serde_json::from_str(&stored).expect("JSON");

        assert_eq!(
            serde_json::to_value(loaded.to_state()).expect("JSON"),
            serde_json::to_value(&state).expect("JSON")
        );
    }

    #[test]
    fn a_pending_authorization_expires() {
        let mut pending = PendingAuthorization {
            server: String::new(),
            client_id: String::new(),
            client_secret: None,
            redirect_uri: String::new(),
            csrf_token: String::new(),
            pkce_verifier: String::new(),
            expected_issuer: None,
            require_issuer: false,
            token_endpoint: None,
            requested_scopes: vec![],
            created_at: 1_000,
        };
        assert!(!pending.is_expired(1_000 + PendingAuthorization::MAX_AGE.as_secs()));
        pending.created_at = 0;
        assert!(pending.is_expired(PendingAuthorization::MAX_AGE.as_secs() + 1));
    }
}
