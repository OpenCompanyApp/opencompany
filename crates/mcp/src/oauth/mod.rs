//! OAuth 2.1 for MCP servers, on `rmcp`'s auth module.
//!
//! MCP's authorization profile is OAuth 2.1 with a few MCP-specific pieces, all of
//! which `rmcp` implements and this module drives:
//!
//! * **Reactive discovery.** Nothing is configured per authorization server. The MCP
//!   server answers 401 with a `WWW-Authenticate` challenge that names its protected
//!   resource metadata; that names the authorization server; that publishes its
//!   metadata. The challenge is on the [`Error::AuthorizationRequired`] a connection
//!   fails with, and [`OAuth::authorize`] seeds discovery with it.
//! * **PKCE with S256, the RFC 8707 `resource` indicator, and the RFC 9207 `iss`
//!   check** on the callback. The code goes only to the token endpoint the
//!   authorization was started for.
//! * **Client registration in the direction's order**: a Client ID Metadata Document
//!   (CIMD) when the authorization server advertises support, then Dynamic Client
//!   Registration, then credentials an admin entered. `rmcp` prefers pre-registered
//!   credentials over everything, so the order is enforced here: registration is
//!   resolved before `rmcp` is asked for an authorization URL, and whatever was
//!   resolved is handed to it as the client identity. A registration already issued
//!   for a server is reused before any of the three, so a server is not registered
//!   anew on every attempt.
//! * **Refresh** from the stored token, including the step-up flow when a server
//!   answers 403 for a missing scope ([`OAuth::upgrade_scope`]).
//!
//! # What lives where
//!
//! Every HTTP request of the flow goes through [`SafeOAuthHttpClient`], which is the
//! application's [`SafeClient`] behind `rmcp`'s `OAuthHttpClient` trait: URLs taken
//! from metadata documents are checked as they are used. Tokens and pending
//! authorizations are stored through [`TokenStore`] and [`AuthorizationStateStore`],
//! which the application implements on its vault; this crate keeps nothing between
//! calls.
//!
//! # The application's part
//!
//! A flow spans two requests. [`OAuth::authorize`] returns the URL to send the user
//! to; the application binds the `state` in it to the user's session. The
//! authorization server then redirects to the application's callback with `code` and
//! `state`, and the application hands that URL to [`OAuth::complete`] in the request
//! that received it, after checking the session binding. This crate verifies the
//! protocol (state, PKCE, issuer); it cannot verify who the browser was.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rmcp::transport::auth::{
    AuthClient, AuthError, AuthorizationManager, AuthorizationMetadata, AuthorizationRequest,
    AuthorizationSession, ClientRegistrationResponse, OAuthClientConfig, OAuthHttpClient,
    OAuthHttpRedirectPolicy,
};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransport;
use serde_json::{Value, json};
use url::Url;

use crate::client::{Limits, Server};
use crate::error::{ConfigError, Error};
use crate::oauth::store::{CredentialStoreAdapter, StateStoreAdapter};
use crate::transport;
use net::SafeClient;

pub mod error;
pub mod http;
pub mod store;

pub use error::OAuthError;
pub use http::SafeOAuthHttpClient;
pub use rmcp::transport::auth::CredentialRefreshGuard;
pub use store::{
    AuthorizationStateStore, InMemoryAuthorizationStateStore, InMemoryTokenStore,
    PendingAuthorization, StoredToken, TokenStore,
};

/// The OIDC registration `application_type` this client registers as: a server-side
/// web application with an HTTPS redirect URI.
pub const APPLICATION_TYPE: &str = "web";

/// A client identity: a client ID and, for a confidential client, its secret.
///
/// It is what an authorization server issued at registration, what a Client ID
/// Metadata Document URL stands for, or what an administrator entered for a server
/// that supports neither (Slack and Google work this way).
#[derive(Clone, PartialEq, Eq)]
pub struct ClientIdentity {
    /// The client identifier.
    pub client_id: String,
    /// The client secret, for a confidential client.
    pub client_secret: Option<String>,
}

impl std::fmt::Debug for ClientIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientIdentity")
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

/// Everything the OAuth flow needs besides storage.
#[derive(Clone)]
pub struct OAuthOptions {
    redirect: Url,
    /// The application's callback URL: where the authorization server returns the
    /// user. HTTPS, or HTTP on loopback for development.
    pub redirect_uri: String,
    /// The name this client registers under with authorization servers.
    pub client_name: String,
    /// The HTTPS URL of this instance's Client ID Metadata Document. When the
    /// authorization server advertises `client_id_metadata_document_supported`, the
    /// document's URL becomes the client ID and nothing is registered.
    pub client_metadata_url: Option<String>,
    /// Credentials an administrator entered, used when CIMD and registration are
    /// both unavailable.
    pub admin_client: Option<ClientIdentity>,
}

impl std::fmt::Debug for OAuthOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthOptions")
            .field("redirect_uri", &self.redirect_uri)
            .field("client_name", &self.client_name)
            .field("client_metadata_url", &self.client_metadata_url)
            .field("admin_client", &self.admin_client)
            .finish()
    }
}

impl OAuthOptions {
    /// Options for a client reachable at `redirect_uri`, with no client metadata
    /// document and no admin credentials.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] when the redirect URI is not an HTTPS URL (or HTTP
    /// on loopback) or has a fragment.
    pub fn new(redirect_uri: impl Into<String>) -> Result<Self, Error> {
        let redirect_uri = redirect_uri.into();
        let parsed = Url::parse(&redirect_uri).map_err(|_| Error::InvalidUrl)?;
        let loopback = match parsed.host() {
            Some(url::Host::Ipv4(address)) => address.is_loopback(),
            Some(url::Host::Ipv6(address)) => address.is_loopback(),
            Some(url::Host::Domain(domain)) => domain == "localhost",
            None => false,
        };
        if parsed.fragment().is_some()
            || !(parsed.scheme() == "https" || (parsed.scheme() == "http" && loopback))
        {
            return Err(Error::InvalidConfig(ConfigError::InvalidRedirectUri));
        }
        Ok(Self {
            redirect: parsed,
            redirect_uri,
            client_name: crate::client::CLIENT_NAME.to_owned(),
            client_metadata_url: None,
            admin_client: None,
        })
    }

    /// Sets the Client ID Metadata Document URL.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] unless it is an HTTPS URL with a non-root path.
    pub fn with_client_metadata_url(mut self, url: impl Into<String>) -> Result<Self, Error> {
        let url = url.into();
        if !is_client_id_url(&url) {
            return Err(Error::InvalidConfig(ConfigError::InvalidClientMetadataUrl));
        }
        self.client_metadata_url = Some(url);
        Ok(self)
    }
}

/// The URL to send the user to.
///
/// It is not a secret: it is what the browser navigates to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authorization {
    /// The authorization endpoint with the request's parameters.
    pub url: String,
}

/// The OAuth flow for every server, over one [`SafeClient`].
#[derive(Clone)]
pub struct OAuth {
    client: SafeOAuthHttpClient,
    tokens: Arc<dyn TokenStore>,
    states: Arc<dyn AuthorizationStateStore>,
    options: OAuthOptions,
}

impl std::fmt::Debug for OAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuth")
            .field("options", &self.options)
            .finish()
    }
}

/// A manager with everything this crate learned while building it.
struct Session {
    manager: AuthorizationManager,
    /// The token the store held when the manager was built.
    stored: Option<StoredToken>,
    /// The authorization server metadata that was resolved, when one was.
    metadata: Option<AuthorizationMetadata>,
}

impl OAuth {
    /// Builds the flow over `http`, storing through `tokens` and `states`.
    pub fn new(
        http: SafeClient,
        tokens: Arc<dyn TokenStore>,
        states: Arc<dyn AuthorizationStateStore>,
        options: OAuthOptions,
    ) -> Self {
        Self {
            client: SafeOAuthHttpClient::new(http),
            tokens,
            states,
            options,
        }
    }

    /// The options in force.
    pub fn options(&self) -> &OAuthOptions {
        &self.options
    }

    /// The token stored for `server`: whether it is connected, and with which
    /// scopes.
    pub async fn stored_token(&self, server: &Url) -> Result<Option<StoredToken>, Error> {
        self.tokens.load(server).await
    }

    /// `true` when `server` has an access token to send.
    pub async fn is_authorized(&self, server: &Url) -> Result<bool, Error> {
        Ok(self
            .tokens
            .load(server)
            .await?
            .is_some_and(|token| token.is_authorized()))
    }

    /// Forgets the token for `server`. The next connection answers 401 and the
    /// user authorizes again.
    pub async fn forget(&self, server: &Url) -> Result<(), Error> {
        self.tokens.clear(server).await
    }

    /// Starts an authorization and returns the URL to send the user to.
    ///
    /// `challenge` is the `WWW-Authenticate` value from the 401 that stopped the
    /// connection ([`Error::challenge`]); discovery is seeded from it. Without one
    /// (a user clicking "connect" before any request was made) discovery probes the
    /// server instead. `scopes` are the scopes to request; empty lets the server's
    /// challenge and metadata decide.
    ///
    /// The attempt is stored under its `state` in the [`AuthorizationStateStore`];
    /// the application binds that `state` to the user's session and drops it after
    /// [`PendingAuthorization::MAX_AGE`].
    ///
    /// # Errors
    ///
    /// [`Error::OAuth`] with [`OAuthError::DiscoveryFailed`] or
    /// [`OAuthError::InvalidServerMetadata`] when the server publishes no usable
    /// OAuth metadata, [`OAuthError::RegistrationFailed`] when no client identity is
    /// available, [`OAuthError::PkceUnsupported`], and the network variants.
    pub async fn authorize(
        &self,
        server: &Url,
        challenge: Option<&str>,
        scopes: &[String],
    ) -> Result<Authorization, Error> {
        let mut manager = self.manager(server, None).await?;
        let stored = self.tokens.load(server).await?;
        let resolution = manager
            .resolve_metadata_from_challenge(challenge)
            .await
            .map_err(map_auth)?;
        manager.set_metadata(resolution.metadata.clone());

        let mut scopes = scopes.to_vec();
        if scopes.is_empty() {
            // The server's challenge and resource metadata decide; `rmcp` adds
            // `offline_access` when the authorization server offers it.
            scopes = manager.select_scopes(None, &[]);
        }

        // Invariant: registration is resolved before `rmcp` sees the request, so
        // its preference for a pre-registered identity enforces the direction's
        // order (CIMD, then registration, then admin credentials) instead of
        // overriding it.
        let identity = match &stored {
            Some(stored) => ClientIdentity {
                client_id: stored.client_id.clone(),
                client_secret: stored.client_secret.clone(),
            },
            None => {
                let identity = self.register(&resolution.metadata, &scopes).await?;
                self.tokens
                    .save(
                        server,
                        &StoredToken::registration(
                            identity.client_id.clone(),
                            identity.client_secret.clone(),
                        ),
                    )
                    .await?;
                identity
            }
        };

        let mut request = AuthorizationRequest::new(self.options.redirect_uri.clone())
            .with_preregistered_client(identity.client_id.clone())
            .with_client_name(self.options.client_name.clone())
            .with_application_type(APPLICATION_TYPE);
        if let Some(secret) = &identity.client_secret {
            request = request.with_client_secret(secret.clone());
        }
        if !scopes.is_empty() {
            request = request.with_scopes(scopes);
        }

        manager.set_state_store(StateStoreAdapter::recording(
            Arc::clone(&self.states),
            server,
            &identity.client_id,
            identity.client_secret.as_deref(),
            &self.options.redirect_uri,
        ));
        let authorization = AuthorizationSession::new(manager, request)
            .await
            .map_err(|(_, error)| map_auth(error))?;
        Ok(Authorization {
            url: authorization.auth_url,
        })
    }

    /// Finishes an authorization with the URL the authorization server redirected
    /// the user back to.
    ///
    /// The callback's `state` names the stored attempt; its PKCE verifier, the
    /// expected issuer and the token endpoint are read from it, the `iss` the callback
    /// carries is checked, and the code is exchanged. The token is stored through the
    /// [`TokenStore`].
    ///
    /// # Errors
    ///
    /// [`OAuthError::AuthorizationFailed`] for a callback that is not this
    /// application's or an attempt started for another authorization server,
    /// [`OAuthError::UnknownAuthorizationState`] when the state names
    /// no stored attempt (never issued, expired, or already used),
    /// [`OAuthError::TokenExchangeFailed`], and the network variants. The stored
    /// attempt is kept on every other failure, so a callback that failed for a
    /// transient reason can be retried.
    pub async fn complete(&self, callback_url: &str) -> Result<(), Error> {
        let callback = Url::parse(callback_url).map_err(|_| Error::InvalidUrl)?;
        let not_ours = || Error::OAuth(OAuthError::AuthorizationFailed);
        // The callback must be the URL this application registered; anything else
        // is not the authorization server answering us.
        if callback.scheme() != self.options.redirect.scheme()
            || callback.host_str() != self.options.redirect.host_str()
            || callback.port_or_known_default() != self.options.redirect.port_or_known_default()
            || callback.path() != self.options.redirect.path()
        {
            return Err(not_ours());
        }
        let state = query_parameter(&callback, "state").ok_or_else(not_ours)?;
        let code = query_parameter(&callback, "code").ok_or_else(not_ours)?;
        let issuer = query_parameter(&callback, "iss");

        let Some(pending) = self.states.load(&state).await? else {
            return Err(Error::OAuth(OAuthError::UnknownAuthorizationState));
        };
        if pending.is_expired(now_epoch_secs()) {
            self.states.delete(&state).await?;
            return Err(Error::OAuth(OAuthError::UnknownAuthorizationState));
        }
        let server = Url::parse(&pending.server).map_err(|_| Error::InvalidUrl)?;
        let mut manager = self
            .manager(&server, pending.client_secret.as_deref())
            .await?;
        // The resource indicator and the issuer must be the ones the authorization
        // server publishes now; the authorization request used them too.
        let resolution = manager.resolve_metadata().await.map_err(map_auth)?;
        manager.set_metadata(resolution.metadata);
        let mut client =
            OAuthClientConfig::new(pending.client_id.clone(), pending.redirect_uri.clone())
                .with_application_type(APPLICATION_TYPE);
        if let Some(secret) = &pending.client_secret {
            client = client.with_client_secret(secret.clone());
        }
        manager.configure_client(client).map_err(map_auth)?;
        manager.set_state_store(StateStoreAdapter::replaying(
            Arc::clone(&self.states),
            pending,
        ));
        manager
            .exchange_code_for_token_with_issuer(&code, &state, issuer.as_deref())
            .await
            .map_err(map_auth)?;
        Ok(())
    }

    /// Starts a step-up authorization for `required_scope` and returns the URL to
    /// send the user to. The token must already exist: this widens its grant.
    ///
    /// # Errors
    ///
    /// [`OAuthError::AuthorizationRequired`] when there is no token to widen, and
    /// what [`OAuth::authorize`] reports.
    pub async fn upgrade_scope(
        &self,
        server: &Url,
        required_scope: &str,
    ) -> Result<Authorization, Error> {
        let session = self.session(server).await?;
        let stored = session
            .stored
            .filter(|token: &StoredToken| token.is_authorized())
            .ok_or(Error::OAuth(OAuthError::AuthorizationRequired))?;
        let Session {
            mut manager,
            metadata,
            ..
        } = session;
        // The grant grows: the scopes already held stay and the new one is added,
        // whatever a fresh manager may remember of the previous round.
        let mut scopes = stored.scopes.clone();
        if !scopes.iter().any(|scope| scope == required_scope) {
            scopes.push(required_scope.to_owned());
        }
        if !scopes.iter().any(|scope| scope == "offline_access")
            && metadata
                .as_ref()
                .and_then(|metadata| metadata.scopes_supported.as_ref())
                .is_some_and(|supported| supported.iter().any(|scope| scope == "offline_access"))
        {
            scopes.push("offline_access".to_owned());
        }
        manager.set_state_store(StateStoreAdapter::recording(
            Arc::clone(&self.states),
            server,
            &stored.client_id,
            stored.client_secret.as_deref(),
            &self.options.redirect_uri,
        ));
        let url = manager
            .get_authorization_url(&scopes.iter().map(String::as_str).collect::<Vec<_>>())
            .await
            .map_err(map_auth)?;
        Ok(Authorization { url })
    }

    /// The transport for a server with a stored token: `rmcp`'s client with the
    /// token attached and refreshed.
    pub(crate) async fn transport(
        &self,
        http: &SafeClient,
        server: &Server,
        limits: Limits,
    ) -> Result<StreamableHttpClientTransport<AuthClient<reqwest::Client>>, Error> {
        let session = self.session(server.url()).await?;
        if !session
            .stored
            .as_ref()
            .is_some_and(StoredToken::is_authorized)
        {
            return Err(Error::OAuth(OAuthError::AuthorizationRequired));
        }
        transport::authorized(http, server, limits, session.manager)
    }

    /// A manager for an authorized `server`: metadata resolved, the client
    /// configured so `rmcp` can refresh the token, and the credential store
    /// attached.
    ///
    /// With no token stored the manager is bare, which is what a first
    /// authorization starts from.
    async fn session(&self, server: &Url) -> Result<Session, Error> {
        let mut manager = self.manager(server, None).await?;
        let mut stored = self.tokens.load(server).await?;
        let mut metadata = None;
        if let Some(token) = &stored {
            let resolution = manager.resolve_metadata().await.map_err(map_auth)?;
            // Invariant: a token is never sent to an authorization server other
            // than the one that issued it. A changed issuer means the server was
            // re-pointed, and the old grant is forgotten.
            if let (Some(previous), Some(current)) = (&token.issuer, &resolution.metadata.issuer)
                && previous != current
            {
                self.tokens.clear(server).await?;
                stored = None;
            } else {
                manager.set_metadata(resolution.metadata.clone());
                metadata = Some(resolution.metadata);
                let mut client = OAuthClientConfig::new(
                    token.client_id.clone(),
                    self.options.redirect_uri.clone(),
                )
                .with_application_type(APPLICATION_TYPE);
                if let Some(secret) = &token.client_secret {
                    client = client.with_client_secret(secret.clone());
                }
                manager.configure_client(client).map_err(map_auth)?;
            }
        }
        Ok(Session {
            manager,
            stored,
            metadata,
        })
    }

    /// A bare manager for `server`: the OAuth HTTP client and the credential store.
    async fn manager(
        &self,
        server: &Url,
        client_secret: Option<&str>,
    ) -> Result<AuthorizationManager, Error> {
        let client: Arc<dyn OAuthHttpClient> = Arc::new(self.client.clone());
        let mut manager = AuthorizationManager::new_with_oauth_http_client(server.clone(), client)
            .await
            .map_err(map_auth)?;
        manager.set_credential_store(CredentialStoreAdapter::new(
            Arc::clone(&self.tokens),
            server,
            client_secret,
        ));
        Ok(manager)
    }

    /// Resolves the client identity for a first authorization: CIMD, then Dynamic
    /// Client Registration, then admin credentials.
    async fn register(
        &self,
        metadata: &AuthorizationMetadata,
        scopes: &[String],
    ) -> Result<ClientIdentity, Error> {
        let cimd_supported = metadata
            .additional_fields
            .get("client_id_metadata_document_supported")
            .and_then(Value::as_bool)
            == Some(true);
        // 1. A Client ID Metadata Document: the document's URL is the client ID.
        if cimd_supported {
            match &self.options.client_metadata_url {
                Some(url) if is_client_id_url(url) => {
                    return Ok(ClientIdentity {
                        client_id: url.clone(),
                        client_secret: None,
                    });
                }
                Some(_) => return Err(Error::OAuth(OAuthError::InvalidServerMetadata)),
                None => {}
            }
        }
        // 2. Dynamic Client Registration, as a public client.
        let mut registration_failure = None;
        if let Some(endpoint) = &metadata.registration_endpoint {
            validate_for_authorization_code(metadata)?;
            match self.dynamic_registration(endpoint, scopes).await {
                Ok(identity) => return Ok(identity),
                Err(error) => registration_failure = Some(error),
            }
        }
        // 3. Credentials an administrator entered.
        if let Some(admin) = &self.options.admin_client {
            return Ok(admin.clone());
        }
        Err(registration_failure.unwrap_or_else(|| Error::OAuth(OAuthError::RegistrationFailed)))
    }

    /// Registers this client at `endpoint`.
    ///
    /// The request is the one the MCP authorization specification prescribes: a
    /// public client (no client authentication) for the authorization code and
    /// refresh token grants, with PKCE.
    async fn dynamic_registration(
        &self,
        endpoint: &str,
        scopes: &[String],
    ) -> Result<ClientIdentity, Error> {
        let mut registration = json!({
            "client_name": self.options.client_name,
            "redirect_uris": [self.options.redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "token_endpoint_auth_method": "none",
            "response_types": ["code"],
            "application_type": APPLICATION_TYPE,
        });
        if let Some(object) = registration.as_object_mut()
            && !scopes.is_empty()
        {
            object.insert("scope".to_owned(), Value::String(scopes.join(" ")));
        }
        let request = oauth2::http::Request::builder()
            .method("POST")
            .uri(endpoint)
            .header("content-type", "application/json")
            .body(
                serde_json::to_vec(&registration).map_err(|_| Error::Internal {
                    detail: "registration request could not be serialised",
                })?,
            )
            .map_err(|_| Error::OAuth(OAuthError::InvalidServerMetadata))?;
        let response = self
            .client
            .send(request, OAuthHttpRedirectPolicy::Follow)
            .await?;
        if !response.status().is_success() {
            return Err(Error::OAuth(OAuthError::RegistrationFailed));
        }
        let registration: ClientRegistrationResponse = serde_json::from_slice(response.body())
            .map_err(|_| Error::OAuth(OAuthError::RegistrationFailed))?;
        Ok(ClientIdentity {
            client_id: registration.client_id,
            // An empty secret means a public client.
            client_secret: registration
                .client_secret
                .filter(|secret| !secret.is_empty()),
        })
    }
}

/// The checks `rmcp` makes before it builds an authorization URL, made here before
/// a client is registered at all: there is no point registering with a server that
/// cannot run the flow.
fn validate_for_authorization_code(metadata: &AuthorizationMetadata) -> Result<(), Error> {
    if let Some(types) = &metadata.response_types_supported
        && !types.iter().any(|value| value == "code")
    {
        return Err(Error::OAuth(OAuthError::AuthorizationFailed));
    }
    match &metadata.code_challenge_methods_supported {
        // This client always sends an S256 challenge. A server that advertises
        // methods without it cannot run the flow; one that omits the field is
        // tolerated, as `rmcp` tolerates it.
        Some(methods) if !methods.iter().any(|method| method == "S256") => {
            Err(Error::OAuth(OAuthError::PkceUnsupported))
        }
        _ => Ok(()),
    }
}

/// `true` for an HTTPS URL with a host and a non-root path, which is the only shape
/// a URL-based client ID may have (SEP-991).
fn is_client_id_url(candidate: &str) -> bool {
    Url::parse(candidate)
        .is_ok_and(|url| url.scheme() == "https" && url.host_str().is_some() && url.path() != "/")
}

/// Maps an `rmcp` auth failure to this crate's error, recovering the typed network
/// error a discovery request failed with.
fn map_auth(error: AuthError) -> Error {
    match error {
        AuthError::DiscoveryRequestFailed { source, .. } => match source.downcast::<Error>() {
            Ok(error) => *error,
            Err(other) => crate::error::from_chain(other.as_ref()),
        },
        AuthError::HttpError(reqwest_error) => crate::error::from_reqwest(reqwest_error),
        other => Error::OAuth(OAuthError::from_auth(&other)),
    }
}

/// The first value of `name` in the URL's query.
fn query_parameter(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

/// Seconds since the Unix epoch, or zero if the clock is before it.
fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redirect_uri_must_be_https_or_loopback() {
        assert!(OAuthOptions::new("https://app.example/connections/callback").is_ok());
        assert!(OAuthOptions::new("http://127.0.0.1:8080/callback").is_ok());
        assert!(OAuthOptions::new("http://localhost/callback").is_ok());
        assert!(OAuthOptions::new("http://app.example/callback").is_err());
        assert!(OAuthOptions::new("https://app.example/callback#frag").is_err());
        assert!(OAuthOptions::new("not a url").is_err());
    }

    #[test]
    fn a_client_metadata_url_must_be_https_with_a_path() {
        let options = OAuthOptions::new("https://app.example/cb").expect("valid");
        assert!(
            options
                .clone()
                .with_client_metadata_url("https://app.example/client-metadata.json")
                .is_ok()
        );
        assert!(
            options
                .with_client_metadata_url("http://app.example/x")
                .is_err()
        );
        assert!(
            OAuthOptions::new("https://app.example/cb")
                .expect("valid")
                .with_client_metadata_url("https://app.example/")
                .is_err()
        );
    }

    #[test]
    fn query_parameters_are_read_from_the_callback() {
        let url = Url::parse("https://app.example/cb?code=a&state=s&iss=https%3A%2F%2Fas.example")
            .expect("parses");

        assert_eq!(query_parameter(&url, "code").as_deref(), Some("a"));
        assert_eq!(query_parameter(&url, "state").as_deref(), Some("s"));
        assert_eq!(
            query_parameter(&url, "iss").as_deref(),
            Some("https://as.example")
        );
        assert_eq!(query_parameter(&url, "missing"), None);
    }

    #[test]
    fn an_identity_never_prints_its_secret() {
        let identity = ClientIdentity {
            client_id: "client-1".to_owned(),
            client_secret: Some("secret-1".to_owned()),
        };

        assert!(!format!("{identity:?}").contains("secret-1"));
    }
}
