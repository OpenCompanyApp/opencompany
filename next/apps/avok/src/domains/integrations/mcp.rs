//! MCP definitions, credential projection and the boundary to the MCP client.

use std::{collections::HashMap, time::Duration};

use laravel::{config::Env, time::Timestamp};
use mcp_client::{Authentication, Client, ClientOptions, Server};
use net::{NetPolicy, SafeClient};
use reqwest::header::{HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::models::{
    agents::grants,
    integrations::mcp::{self, McpServer},
    workspace_scope::WorkspaceScope,
};

use super::{
    config, encrypt, encrypter, invalid,
    providers::{endpoint, filled, public_url},
};

/// Cached discovery metadata. Full tool definitions stay server-side.
struct Discovery {
    server: Value,
    tools: Value,
}

/// Workspace management over app-owned records and the shared MCP client.
/// Discovery caches metadata without granting agents permission to call tools.
pub(crate) struct Mcp {
    client: Client,
}

impl Mcp {
    /// Load operator-only private destination exceptions. Workspace settings
    /// cannot widen this network policy.
    pub fn from_env(env: &Env) -> Result<Self, Box<dyn std::error::Error>> {
        let mut policy = NetPolicy::new();
        let private = env
            .get::<String>("MCP_ALLOWED_PRIVATE_HOSTS")
            .unwrap_or_default();
        policy.allow_private_hosts(private.split(',').map(str::trim).filter(|s| !s.is_empty()))?;
        policy.any_port().total_timeout(Duration::from_secs(300));
        let mut options = ClientOptions::default();
        if let Some(cap) = env
            .get::<u64>("MCP_MAX_RESPONSE_BYTES")
            .filter(|cap| *cap > 0)
        {
            options.limits.max_response_bytes = cap;
            options.limits.max_sse_event_bytes = cap;
        }
        Ok(Self {
            client: Client::new(SafeClient::new(policy)?).with_options(options),
        })
    }

    /// Save a disabled definition if initial discovery fails, for correction.
    pub async fn create(&self, scope: &WorkspaceScope, input: Input) -> laravel::Result<Value> {
        let (definition, server) = self.definition(input, None)?;
        let discovery = self.inspect(&server, true).await.ok();
        self.insert(scope, definition, discovery).await
    }

    /// Update a workspace MCP definition with its existing encryption and
    /// discovery cache intact. Omitted credentials are kept for the same host.
    pub async fn edit(
        &self,
        scope: &WorkspaceScope,
        id: &str,
        input: Input,
    ) -> laravel::Result<Value> {
        mcp::mutate(scope, async move || {
            let row = mcp::load_server(scope, id).await?;
            let (definition, _) = self.definition(input, Some(mutable(&row)?))?;
            resource(&mcp::replace(scope, id, definition.seal()?).await?)
        })
        .await
    }

    /// Check a local record or draft without storing overrides or discovery.
    pub async fn check(&self, row: Option<&McpServer>, input: Input) -> laravel::Result<()> {
        let prior = row.map(mutable).transpose()?;
        let (_, server) = self.definition(input, prior)?;
        self.inspect(&server, false)
            .await
            .map_err(|_| invalid("url", "Could not connect to the MCP server."))?;
        Ok(())
    }

    /// Refresh cached tools while preventing a concurrent edit from moving the
    /// result to a different definition.
    pub async fn discover(&self, scope: &WorkspaceScope, id: &str) -> laravel::Result<Value> {
        let original = mcp::load_server(scope, id).await?;
        let (_, server) = self.definition(Input::default(), Some(mutable(&original)?))?;
        let discovery = self
            .inspect(&server, true)
            .await
            .map_err(|_| invalid("url", "Could not discover tools on the MCP server."))?;
        mcp::mutate(scope, async move || {
            let current = mcp::load_server(scope, id).await?;
            // Ciphertext changes on every settings mutation, even within
            // the same second as the previous write.
            if original.url != current.url {
                return Err(laravel::abort(409));
            }
            resource(&mcp::store_tools(scope, id, discovery.tools, discovery.server, false).await?)
        })
        .await
    }

    /// Bound the complete remote probe and tool walk, regardless of how many
    /// pages the server returns. Keep upstream URLs and errors out of API data.
    async fn inspect(&self, server: &Server, discover: bool) -> laravel::Result<Discovery> {
        let deadline = tokio::time::Instant::now() + server.timeout();
        let failure = || laravel::Error::msg("MCP server did not return usable metadata.");
        let connection = tokio::time::timeout_at(deadline, self.client.connect(server))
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
            .is_some_and(|s| !matches!(s, "none" | "bearer" | "header"))
        {
            return Err(invalid("auth_type", "Choose none, bearer or header."));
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
        Server::new(&self.url, Authentication::None)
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
            .map(|tool| format!("{name}__{}", snake(tool)))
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
        "auth_type": row.auth_type, "auth_configured": filled(secret), "auth_last_four": last_four,
        "header_name": if row.auth_type == "header" { draft.auth.get("header_name") } else {None},
        "icon": row.icon, "description": row.description, "timeout": row.timeout,
        "tools": tool_summaries(row), "tools_discovered_at": row.tools_discovered_at.map(|ts| ts.to_string()),
        "tools_stale": row.tools_discovered_at.is_none_or(|ts| ts.as_second() < Timestamp::now().as_second() - 3600),
        "created_at": row.created_at.map(|ts| ts.to_string())
    }))
}

fn tool_summaries(row: &McpServer) -> Vec<Value> {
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
            Some(json!({"name": name, "description": description}))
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
