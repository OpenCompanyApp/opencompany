//! MCP definitions, credential projection and the boundary to the MCP client.

use std::{collections::HashMap, sync::Arc, time::Duration};

use laravel::{
    config::Env,
    time::{Timestamp, ToSpan},
};
use laravel_core::context::Context;
use mcp_client::{
    Authentication, Client, ClientIdentity, ClientOptions, OAuth, OAuthOptions, PinnedSet, Server,
};
use net::{NetPolicy, SafeClient};
use reqwest::header::{HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{
    config::vault::Vault,
    models::{
        agents::grants,
        integrations::mcp::{self, McpServer},
        integrations::mcp_vault,
        workspace_scope::WorkspaceScope,
    },
};

use super::{
    config, encrypt, encrypter, invalid,
    mcp_oauth::{CALLBACK, OAuthVault, digest},
    providers::{endpoint, filled, public_url},
};

pub(crate) use super::mcp_oauth::Browser as OAuthBrowser;
pub(crate) use super::mcp_oauth::digest as oauth_digest;

mod pins;
pub(crate) mod runtime;
pub(crate) use pins::save_approvals;

/// Cached discovery metadata. Full tool definitions stay server-side.
struct Discovery {
    server: Value,
    tools: Value,
}

/// Workspace management over app-owned records and the shared MCP client.
/// Discovery caches metadata without granting agents permission to call tools.
pub(crate) struct Mcp {
    client: Client,
    oauth_http: SafeClient,
    vault: Arc<Vault>,
    oauth: Option<OAuthOptions>,
}

impl Mcp {
    /// Load operator-only private destination exceptions. Workspace settings
    /// cannot widen this network policy.
    pub fn from_env(env: &Env, vault: Arc<Vault>) -> Result<Self, Box<dyn std::error::Error>> {
        let mut policy = NetPolicy::new();
        let private = env
            .get::<String>("MCP_ALLOWED_PRIVATE_HOSTS")
            .unwrap_or_default();
        policy.allow_private_hosts(private.split(',').map(str::trim).filter(|s| !s.is_empty()))?;
        policy.any_port();
        let oauth_http = SafeClient::new(policy.clone())?;
        policy.total_timeout(Duration::from_secs(300));
        let mut options = ClientOptions::default();
        if let Some(cap) = env
            .get::<u64>("MCP_MAX_RESPONSE_BYTES")
            .filter(|cap| *cap > 0)
        {
            options.limits.max_response_bytes = cap;
            options.limits.max_sse_event_bytes = cap;
        }
        let http = SafeClient::new(policy)?;
        let oauth = laravel::config::app::App::from_env(env)
            .url
            .parse::<url::Url>()
            .ok()
            .and_then(|origin| origin.join(CALLBACK).ok())
            .and_then(|callback| OAuthOptions::new(callback.to_string()).ok())
            .map(|options| {
                if let Some(metadata) = env
                    .get::<String>("MCP_OAUTH_CLIENT_METADATA_URL")
                    .filter(|url| !url.is_empty())
                {
                    options.with_client_metadata_url(metadata)
                } else {
                    Ok(options)
                }
            })
            .transpose()?;
        Ok(Self {
            client: Client::new(http).with_options(options),
            oauth_http,
            vault,
            oauth,
        })
    }

    /// Save a disabled definition if initial discovery fails, for correction.
    pub async fn create(&self, scope: &WorkspaceScope, input: Input) -> laravel::Result<Value> {
        let (definition, server) = self.definition(input, None)?;
        let discovery = if definition.auth_type == "oauth" {
            None
        } else {
            Self::inspect(&self.client, &server, true).await.ok()
        };
        self.insert(scope, definition, discovery).await
    }

    /// Keep a discovery cache only while the trusted destination and credentials
    /// match. A changed target must be reviewed independently.
    pub async fn edit(
        &self,
        scope: &WorkspaceScope,
        id: &str,
        input: Input,
    ) -> laravel::Result<Value> {
        mcp::mutate(scope, async move || {
            let row = mcp::load_server(scope, id).await?;
            let prior = mutable(&row)?;
            let (definition, _) = self.definition(input, Some(prior.clone()))?;
            if !prior.same_target(&definition) {
                mcp_vault::detach(scope, id).await?;
                mcp::reset_trust(scope, id).await?;
            }
            resource(&mcp::replace(scope, id, definition.seal()?).await?)
        })
        .await
    }

    /// Check a local record or draft without storing overrides or discovery.
    pub async fn check(
        &self,
        scope: &WorkspaceScope,
        row: Option<&McpServer>,
        input: Input,
    ) -> laravel::Result<()> {
        let prior = row.map(mutable).transpose()?;
        let (draft, server) = self.definition(input, prior.clone())?;
        let client = if draft.auth_type == "oauth" {
            let saved = row
                .filter(|_| {
                    prior
                        .as_ref()
                        .is_some_and(|prior| prior.same_target(&draft))
                })
                .ok_or_else(|| invalid("auth_type", "Authorize the saved MCP server first."))?;
            self.scoped_client(scope, saved, &draft, &server).await?
        } else {
            self.client.clone()
        };
        Self::inspect(&client, &server, false)
            .await
            .map_err(|_| invalid("url", "Could not connect to the MCP server."))?;
        Ok(())
    }

    /// Refresh cached tools while preventing a concurrent edit from moving the
    /// result to a different definition.
    pub async fn discover(&self, scope: &WorkspaceScope, id: &str) -> laravel::Result<Value> {
        let original = mcp::load_server(scope, id).await?;
        let (draft, server) = self.definition(Input::default(), Some(mutable(&original)?))?;
        let client = self
            .scoped_client(scope, &original, &draft, &server)
            .await?;
        let discovery = Self::inspect(&client, &server, true)
            .await
            .map_err(|_| invalid("url", "Could not discover tools on the MCP server."))?;
        mcp::mutate(scope, async move || {
            let current = mcp::load_server(scope, id).await?;
            // Ciphertext changes on every settings mutation, even within
            // the same second as the previous write.
            if original.url != current.url || original.trust_revision != current.trust_revision {
                return Err(laravel::abort(409));
            }
            let listed =
                mcp::store_tools(scope, id, discovery.tools, discovery.server, false).await?;
            let prior = pins::pinned(&listed)?;
            let tools = pins::listed(&listed);
            let diff = prior
                .diff(&tools)
                .map_err(|_| invalid("url", "MCP tools have duplicate names."))?;
            let mut retained = PinnedSet::new();
            for unchanged in diff.callable() {
                retained.pin(unchanged);
            }
            if prior != retained {
                return resource(
                    &mcp::save_pins(scope, id, serde_json::to_value(retained)?).await?,
                );
            }
            resource(&listed)
        })
        .await
    }

    /// Bound the complete remote probe and tool walk, regardless of how many
    /// pages the server returns. Keep upstream URLs and errors out of API data.
    async fn inspect(
        client: &Client,
        server: &Server,
        discover: bool,
    ) -> laravel::Result<Discovery> {
        let deadline = tokio::time::Instant::now() + server.timeout();
        let failure = || laravel::Error::msg("MCP server did not return usable metadata.");
        let connection = tokio::time::timeout_at(deadline, client.connect(server))
            .await
            .map_err(|_| failure())?
            .map_err(|_| failure())?;
        let server = connection.server_info();
        let tools = if discover {
            tokio::time::timeout_at(deadline, connection.list_tools())
                .await
                .map_err(|_| failure())
                .and_then(|tools| tools.map_err(|_| failure()))
        } else {
            Ok(Vec::new())
        };
        let _ = connection.close().await;
        Ok(Discovery {
            server: serde_json::to_value(server).map_err(|_| failure())?,
            tools: serde_json::to_value(tools?).map_err(|_| failure())?,
        })
    }

    /// Use the same scoped vault for management, scheduled discovery and calls.
    async fn scoped_client(
        &self,
        scope: &WorkspaceScope,
        row: &McpServer,
        draft: &Draft,
        server: &Server,
    ) -> laravel::Result<Client> {
        if draft.auth_type != "oauth" {
            return Ok(self.client.clone());
        }
        // A new connection can have credentials for a different URL. Resolve
        // the link and verify the definition revision in one short transition.
        let link = mcp::mutate(scope, async || {
            let current = mcp::load_server(scope, &row.id).await?;
            if current.url != row.url || current.trust_revision != row.trust_revision {
                return Err(laravel::abort(409));
            }
            mcp_vault::connection(scope, &row.id)
                .await?
                .ok_or_else(oauth_failure)
        })
        .await?;
        Ok(self
            .client
            .clone()
            .with_oauth(self.flow(scope, &row.id, draft, server, link.id, None)?))
    }

    fn flow(
        &self,
        scope: &WorkspaceScope,
        id: &str,
        draft: &Draft,
        server: &Server,
        connection: laravel::str::Uuid,
        browser: Option<OAuthBrowser>,
    ) -> laravel::Result<OAuth> {
        let mut options = self.oauth.clone().ok_or_else(|| {
            invalid(
                "oauth",
                "MCP OAuth requires a public HTTPS application URL.",
            )
        })?;
        options.admin_client = draft
            .auth
            .get("client_id")
            .and_then(Value::as_str)
            .map(|id| ClientIdentity {
                client_id: id.into(),
                client_secret: draft
                    .auth
                    .get("client_secret")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            });
        let store = Arc::new(OAuthVault {
            context: Context::current()
                .ok_or_else(|| laravel::Error::msg("Missing MCP OAuth application context."))?,
            key: Arc::clone(&self.vault),
            scope: *scope,
            connection,
            server: id.into(),
            endpoint: server.url().clone(),
            browser,
        });
        Ok(OAuth::new(
            self.oauth_http.clone(),
            store.clone(),
            store,
            options,
        ))
    }

    /// Start a browser-bound exchange for a saved server, creating its vault
    /// connection once. The challenge is sent only to the client library.
    pub(crate) async fn oauth_start(
        &self,
        scope: &WorkspaceScope,
        id: &str,
        browser: OAuthBrowser,
    ) -> laravel::Result<String> {
        if self.oauth.is_none() {
            return Err(invalid(
                "oauth",
                "MCP OAuth requires a public HTTPS application URL.",
            ));
        }
        let actor = &browser.actor;
        let (draft, server, connection) = mcp::mutate(scope, async || {
            let row = mcp::load_server(scope, id).await?;
            let (draft, server) = self.definition(Input::default(), Some(mutable(&row)?))?;
            if draft.auth_type != "oauth" {
                return Err(oauth_failure());
            }
            let connection = mcp_vault::attach(scope, id, &row.name, actor).await?;
            Ok((draft, server, connection))
        })
        .await?;
        let flow = self.flow(scope, id, &draft, &server, connection, Some(browser))?;
        let probe = Server::new(server.url().as_str(), Authentication::None)
            .map_err(|_| oauth_failure())?;
        let challenge = match tokio::time::timeout(
            Duration::from_secs(10),
            self.client.connect(&probe),
        )
        .await
        {
            Ok(Ok(connection)) => {
                let _ = connection.close().await;
                None
            }
            Ok(Err(error)) => error.challenge().cloned(),
            Err(_) => None,
        };
        let request = flow.authorize(
            server.url(),
            challenge.as_ref().map(mcp_client::Challenge::as_str),
            &[],
        );
        tokio::time::timeout(Duration::from_secs(60), request)
            .await
            .map_err(|_| oauth_failure())?
            .map(|grant| grant.url)
            .map_err(|_| oauth_failure())
    }

    /// Finish an exact pending callback. The configured callback origin wins
    /// over request headers; a shared lock prevents concurrent code exchange.
    pub(crate) async fn oauth_complete(
        &self,
        scope: &WorkspaceScope,
        id: &str,
        browser: OAuthBrowser,
        state: &str,
        query: &str,
    ) -> laravel::Result<()> {
        let lock = laravel::cache::lock(
            &format!("mcp-oauth-callback:{}", digest(state)),
            90.seconds(),
        )?;
        lock.block(5.seconds())
            .get(|| async move {
                let row = mcp::load_server(scope, id).await?;
                let (draft, server) = self.definition(Input::default(), Some(mutable(&row)?))?;
                let link = mcp_vault::connection(scope, id)
                    .await?
                    .ok_or_else(oauth_failure)?;
                let flow = self.flow(scope, id, &draft, &server, link.id, Some(browser))?;
                let callback = format!("{}?{query}", flow.options().redirect_uri);
                tokio::time::timeout(Duration::from_secs(60), flow.complete(&callback))
                    .await
                    .map_err(|_| oauth_failure())?
                    .map_err(|_| oauth_failure())
            })
            .await
    }

    async fn insert(
        &self,
        scope: &WorkspaceScope,
        draft: Draft,
        discovery: Option<Discovery>,
    ) -> laravel::Result<Value> {
        mcp::mutate(scope, async move || {
            let base_slug = slug(&draft.name);
            let mut row = mcp::add_server(scope, &base_slug, draft.seal()?).await?;
            if let Some(discovery) = discovery {
                row = mcp::store_tools(scope, &row.id, discovery.tools, discovery.server, true)
                    .await?;
            }
            resource(&row)
        })
        .await
    }

    /// Apply and validate a patch. Existing records can keep their auth only
    /// for the same endpoint origin, and legacy custom headers stay private.
    fn definition(&self, input: Input, prior: Option<Draft>) -> laravel::Result<(Draft, Server)> {
        let mut draft = prior.unwrap_or_default();
        if let Some(url) = input.url {
            let parsed =
                endpoint(&url).ok_or_else(|| invalid("url", "Enter an HTTP or HTTPS URL."))?;
            if endpoint(&draft.url).is_some_and(|previous| previous.origin() != parsed.origin()) {
                draft.auth.clear();
                draft.headers.clear();
            }
            draft.url = url;
        }
        endpoint(&draft.url).ok_or_else(|| invalid("url", "Enter an HTTP or HTTPS URL."))?;
        self.client
            .check_url(&draft.url)
            .map_err(|_| invalid("url", "This MCP endpoint is blocked by network policy."))?;

        if let Some(auth_type) = input.auth_type
            && auth_type != draft.auth_type
        {
            draft.auth.clear();
            if auth_type == "oauth" {
                draft.headers.clear();
            }
            draft.auth_type = auth_type;
        }
        if let Some(auth) = input.auth_config {
            draft.auth.extend(auth);
        }
        if let Some(name) = input.name {
            draft.name = name;
        }
        if let Some(icon) = input.icon {
            draft.icon = icon;
        }
        if let Some(description) = input.description {
            draft.description = description;
        }
        if let Some(timeout) = input.timeout {
            draft.timeout = timeout;
        }
        if let Some(enabled) = input.enabled {
            draft.enabled = enabled;
        }
        let server = draft.connection()?;
        Ok((draft, server))
    }

    /// Add the PHP fixture without any vendor network calls.
    pub async fn seed(&self, scope: &WorkspaceScope) -> laravel::Result<()> {
        mcp::mutate(scope, async || {
            if mcp::list(scope)
                .await?
                .iter()
                .any(|row| row.slug == "reference_mcp")
            {
                return Ok(());
            }
            let definition = Draft {
                name: "Reference MCP".into(),
                url: "https://mcp.example.test/mcp".into(),
                ..Draft::default()
            };
            let row = mcp::add_server(scope, "reference_mcp", definition.seal()?).await?;
            mcp::store_tools(
                scope,
                &row.id,
                json!([{"name": "fixture_tool", "description": "Fixture tool"}]),
                json!(null),
                true,
            )
            .await?;
            Ok(())
        })
        .await
    }
}

fn oauth_failure() -> laravel::Error {
    invalid(
        "oauth",
        "MCP authorization could not be completed. Start authorization again.",
    )
}

/// Validate supplied fields and whether they are admitted by this operation.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    #[serde(default, deserialize_with = "present")]
    name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    url: Option<String>,
    #[serde(default, deserialize_with = "present")]
    auth_type: Option<String>,
    #[serde(default, deserialize_with = "present")]
    auth_config: Option<Map<String, Value>>,
    #[serde(default, deserialize_with = "present")]
    timeout: Option<i32>,
    #[serde(default, deserialize_with = "present")]
    icon: Option<String>,
    #[serde(default, deserialize_with = "present")]
    description: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    enabled: Option<bool>,
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// Route validation shape. Checks never accept stored presentation fields.
pub(crate) enum Operation {
    Create,
    Patch,
    DraftCheck,
    SavedCheck,
}

impl Input {
    pub fn validate(&self, operation: Operation) -> laravel::Result<()> {
        if matches!(operation, Operation::Create) && self.name.is_none() {
            return Err(invalid("name", "Enter a server name."));
        }
        if matches!(operation, Operation::Create | Operation::DraftCheck) && self.url.is_none() {
            return Err(invalid("url", "Enter an HTTP or HTTPS URL."));
        }
        if matches!(operation, Operation::DraftCheck | Operation::SavedCheck)
            && (self.name.is_some() || self.icon.is_some() || self.description.is_some())
            || !matches!(operation, Operation::Patch) && self.enabled.is_some()
        {
            return Err(invalid("body", "Supply the documented JSON fields."));
        }
        for (field, value, min, max) in [
            ("name", self.name.as_deref(), 1, 255),
            ("url", self.url.as_deref(), 1, 2048),
            ("icon", self.icon.as_deref(), 1, 100),
            (
                "description",
                self.description.as_ref().and_then(|v| v.as_deref()),
                0,
                500,
            ),
        ] {
            if value.is_some_and(|s| {
                !(min..=max).contains(&s.chars().count())
                    || s.contains('\0')
                    || min > 0 && s.trim().is_empty()
            }) {
                return Err(invalid(field, "Enter a valid server setting."));
            }
        }
        if self.timeout.is_some_and(|n| !(5..=300).contains(&n)) {
            return Err(invalid("timeout", "Enter a timeout from 5 to 300 seconds."));
        }
        if self
            .auth_type
            .as_deref()
            .is_some_and(|s| !matches!(s, "none" | "bearer" | "header" | "oauth"))
        {
            return Err(invalid(
                "auth_type",
                "Choose none, bearer, header or OAuth.",
            ));
        }
        if let Some(auth) = &self.auth_config {
            for (field, value) in auth {
                let allowed = value.as_str().is_some_and(|text| {
                    !text.is_empty()
                        && match field.as_str() {
                            "header_name" => {
                                text.len() <= 128
                                    && reqwest::header::HeaderName::from_bytes(text.as_bytes())
                                        .is_ok()
                            }
                            "token" | "header_value" => {
                                text.len() <= 4096
                                    && reqwest::header::HeaderValue::from_str(text).is_ok()
                            }
                            "client_id" | "client_secret" => {
                                text.len() <= 4096 && !text.chars().any(char::is_control)
                            }
                            _ => false,
                        }
                });
                if !allowed {
                    return Err(invalid("auth_config", "Enter valid authentication fields."));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Draft {
    name: String,
    url: String,
    auth_type: String,
    auth: Map<String, Value>,
    headers: Map<String, Value>,
    enabled: bool,
    timeout: i32,
    icon: String,
    description: Option<String>,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            name: String::new(),
            url: String::new(),
            auth_type: "none".into(),
            auth: Map::new(),
            headers: Map::new(),
            enabled: false,
            timeout: 30,
            icon: "ph:plug".into(),
            description: None,
        }
    }
}

impl Draft {
    fn same_target(&self, other: &Self) -> bool {
        endpoint(&self.url) == endpoint(&other.url)
            && self.auth_type == other.auth_type
            && self.auth == other.auth
            && self.headers == other.headers
    }

    /// Apply authentication only after URL policy validation. The adapter owns
    /// request-time DNS/IP validation through SafeClient.
    fn connection(&self) -> laravel::Result<Server> {
        let mut headers = HashMap::new();
        for (name, value) in &self.headers {
            if let Some(value) = value.as_str() {
                header(&mut headers, name, value)?;
            }
        }
        match self.auth_type.as_str() {
            "bearer" => {
                if let Some(token) = self.auth.get("token").and_then(Value::as_str) {
                    header(&mut headers, "authorization", &format!("Bearer {token}"))?;
                }
            }
            "header" => {
                if let Some(value) = self.auth.get("header_value").and_then(Value::as_str) {
                    header(
                        &mut headers,
                        self.auth
                            .get("header_name")
                            .and_then(Value::as_str)
                            .unwrap_or("authorization"),
                        value,
                    )?;
                }
            }
            _ => {}
        }
        let auth = if self.auth_type == "oauth" {
            Authentication::OAuth
        } else {
            Authentication::None
        };
        Server::new(&self.url, auth)
            .map_err(|_| invalid("url", "Enter an HTTP or HTTPS URL."))?
            .with_timeout(Duration::from_secs(self.timeout as u64))
            .map_err(|_| invalid("timeout", "Enter a valid request timeout."))?
            .with_headers(headers)
            .map_err(|_| invalid("auth_config", "Enter a valid authentication header."))
    }

    fn seal(self) -> laravel::Result<mcp::Definition> {
        let url = encrypter()?
            .encrypt_string(&self.url)
            .map_err(|_| laravel::Error::msg("MCP endpoint could not be encrypted."))?;
        Ok(mcp::Definition {
            name: self.name,
            url,
            auth_type: self.auth_type,
            auth_config: Some(encrypt(&self.auth)?),
            headers: Value::Object(self.headers),
            enabled: self.enabled,
            icon: self.icon,
            description: self.description,
            timeout: self.timeout,
        })
    }
}

/// Parse write-only header credentials. The client reserves its transport headers.
fn header(
    headers: &mut HashMap<HeaderName, HeaderValue>,
    name: &str,
    value: &str,
) -> laravel::Result<()> {
    let bad = || invalid("auth_config", "Enter a valid authentication header.");
    let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| bad())?;
    let value = HeaderValue::from_str(value).map_err(|_| bad())?;
    headers.insert(name, value);
    Ok(())
}

fn mutable(row: &McpServer) -> laravel::Result<Draft> {
    let url = encrypter()?
        .decrypt_string(&row.url)
        .map_err(|_| laravel::Error::msg("MCP endpoint could not be decrypted."))?;
    let auth = row
        .auth_config
        .as_deref()
        .map(config)
        .transpose()?
        .unwrap_or_default();
    Ok(Draft {
        name: row.name.clone(),
        url,
        auth_type: row.auth_type.clone(),
        auth,
        headers: row
            .headers
            .as_ref()
            .and_then(|headers| headers.0.as_object())
            .cloned()
            .unwrap_or_default(),
        enabled: row.enabled,
        timeout: row.timeout,
        icon: row.icon.clone(),
        description: row.description.clone(),
    })
}

/// Remove scoped permissions that reference the retired integration and tools.
pub(crate) async fn remove(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    mcp::mutate(scope, async || {
        let row = mcp::load_server(scope, id).await?;
        let name = format!("mcp_{}", row.slug);
        let tools = tool_summaries(&row)
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .flat_map(|tool| runtime::grant_names(&row, tool))
            .collect::<Vec<_>>();
        grants::remove_mcp_rules(scope, &name, &tools).await?;
        mcp::remove(scope, id).await
    })
    .await
}

/// Return only public endpoints, credential hints and normalized cached metadata.
pub(crate) fn resource(row: &McpServer) -> laravel::Result<Value> {
    let draft = mutable(row)?;
    let secret = match row.auth_type.as_str() {
        "bearer" => draft.auth.get("token"),
        "header" => draft.auth.get("header_value"),
        _ => None,
    };
    let last_four = secret
        .and_then(Value::as_str)
        .filter(|value| value.chars().count() >= 8)
        .map(|value| {
            value
                .chars()
                .skip(value.chars().count() - 4)
                .collect::<String>()
        });
    let url = public_url(&draft.url).then_some(draft.url);
    Ok(json!({
        "id": row.id, "name": row.name, "slug": row.slug, "url": url, "enabled": row.enabled,
        "auth_type": row.auth_type, "auth_configured": if row.auth_type == "oauth" { row.oauth_configured } else { filled(secret) }, "auth_last_four": last_four,
        "header_name": if row.auth_type == "header" { draft.auth.get("header_name") } else {None},
        "icon": row.icon, "description": row.description, "timeout": row.timeout,
        "tools": tool_summaries(row), "tools_discovered_at": row.tools_discovered_at.map(|ts| ts.to_string()),
        "tools_stale": row.tools_discovered_at.is_none_or(|ts| ts.as_second() < Timestamp::now().as_second() - 3600),
        "created_at": row.created_at.map(|ts| ts.to_string())
    }))
}

fn tool_summaries(row: &McpServer) -> Vec<Value> {
    let pins = pins::pinned(row).unwrap_or_default();
    let listed: HashMap<_, _> = pins::listed(row)
        .into_iter()
        .map(|tool| (tool.name().to_owned(), tool))
        .collect();
    row.discovered_tools
        .as_ref()
        .and_then(|tools| tools.0.as_array())
        .into_iter()
        .flatten()
        .filter_map(|tool| {
            let name = tool["name"].as_str()?;
            let description = tool["description"].as_str().unwrap_or_default();
            let short: String = description.chars().take(120).collect();
            let description = if short.len() < description.len() {
                format!("{}...", short.trim_end())
            } else {
                short
            };
            let mut value = json!({"name": name, "description": description});
            if let Some(tool) = listed.get(name) {
                value["definition_hash"] = json!(tool.hash());
                value["approved"] = json!(pins.is_unchanged(tool));
                value["runtime_name"] = json!(runtime::registry_name(&row.slug, &row.id, name));
            }
            Some(value)
        })
        .collect()
}

fn snake(value: &str) -> String {
    let value = value.replace('-', "_");
    let mut snake = String::new();
    for (index, c) in value.chars().enumerate() {
        if c.is_ascii_uppercase() && index != 0 {
            snake.push('_');
        }
        snake.push(c.to_ascii_lowercase());
    }
    snake
}

fn slug(name: &str) -> String {
    let key = deunicode::deunicode(name)
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    if key.is_empty() {
        "mcp".into()
    } else {
        key.chars().take(220).collect()
    }
}
