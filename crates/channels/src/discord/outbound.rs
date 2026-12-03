//! Bot REST calls and interaction follow-up webhooks over reqwest.
//!
//! Preparation is side-effect-free: [`Discord::prepare`] returns the exact
//! request without credentials or I/O, so the app can validate a payload when
//! it queues a delivery. Execution makes one request and never sleeps or
//! retries: Discord's backoff is returned as [`Error::RateLimited`] for the
//! caller's queue, and the latest bucket state is kept for diagnostics.

use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use ed25519_dalek::VerifyingKey;
use reqwest::{Client, StatusCode, Url, header::AUTHORIZATION, multipart};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    Adapter, Capabilities, Content, ConversationKind, Delivered, Destination, Dialect, Error,
    Event, FileLimits, FileRef, Inbound, MessageRef, Outbound, RichText, SendOptions, Streaming,
    Threads, Upload, Webhook,
};

use super::{
    crypto, inbound,
    rate_limit::{self, RateLimit},
    render,
};

/// Discord's limit for message content, in UTF-16 code units.
pub const TEXT_MAX: usize = 2000;

/// Default client ceiling below Discord's 25 MiB multipart request limit.
/// A connection can lower it further to match its destination's file limit.
pub const UPLOAD_MAX: u64 = 20 * 1024 * 1024;

const API_BASE: &str = "https://discord.com/api/v10";
const ATTACHMENT_BASE: &str = "https://cdn.discordapp.com";

// Message flags.
const SUPPRESS_EMBEDS: u64 = 1 << 2;
const SUPPRESS_NOTIFICATIONS: u64 = 1 << 12;

// Thread channel types for `create_thread`.
const ANNOUNCEMENT_THREAD: u64 = 10;
const PUBLIC_THREAD: u64 = 11;
const PRIVATE_THREAD: u64 = 12;

/// Trusted connection configuration. This type intentionally omits Debug.
pub struct Config {
    /// Bot token from the application's Bot page.
    pub bot_token: String,
    /// The application id. It also addresses follow-up webhooks.
    pub application_id: String,
    /// Hex-encoded Ed25519 public key that verifies interaction signatures.
    pub public_key: String,
    /// Shared secret accepting gateway events from the app's own bridge.
    /// `None` rejects every forwarded event.
    pub gateway_secret: Option<String>,
    /// REST origin including the API version.
    pub api_base: Url,
    /// The only origin attachments are downloaded from.
    pub attachment_base: Url,
    pub file_limits: FileLimits,
}

impl Config {
    /// Discord's hosted API with its standard limits.
    pub fn hosted(
        bot_token: String,
        application_id: String,
        public_key: String,
    ) -> Result<Self, Error> {
        Ok(Self {
            bot_token,
            application_id,
            public_key,
            gateway_secret: None,
            api_base: base_url(API_BASE)?,
            attachment_base: base_url(ATTACHMENT_BASE)?,
            file_limits: FileLimits {
                upload: Some(UPLOAD_MAX),
                download: None,
            },
        })
    }
}

/// Configured Discord connection. Construct once and reuse across queue jobs.
pub struct Discord {
    client: Client,
    api_base: Url,
    attachment_base: Url,
    bot_token: String,
    application_id: String,
    key: VerifyingKey,
    gateway_secret: Option<String>,
    limits: FileLimits,
    /// Latest state per `X-RateLimit-Bucket`.
    buckets: Mutex<BTreeMap<String, RateLimit>>,
    global_rate_limit: Mutex<Option<RateLimit>>,
}

/// A side-effect-free REST request: the method, the path under the API base
/// and the JSON body (`null` when Discord expects none). Byte uploads expose
/// their `payload_json` fields because the file itself is multipart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiscordCall {
    pub method: &'static str,
    pub path: String,
    pub json: Value,
}

/// The bot's own user, as returned by `GET /users/@me`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotUser {
    pub id: String,
    pub username: String,
}

/// The kind of thread to create on a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadKind {
    Announcement,
    Public,
    Private,
}

/// Planned request plus the routing information kept out of the wire payload.
struct Planned<'a> {
    call: DiscordCall,
    /// The destination of the message this call returns, when it returns one.
    target: Option<Destination>,
    bytes: Option<(&'a str, &'a [u8])>,
}

impl Discord {
    /// Construct a fail-closed client with bounded timeouts and redirects
    /// disabled. Credentials that cannot work are rejected here, so a
    /// misconfigured connection never accepts a forged request.
    pub fn new(config: Config) -> Result<Self, Error> {
        if !printable(&config.bot_token) {
            return Err(Error::Invalid("Discord bot token"));
        }
        snowflake(&config.application_id).map_err(|_| Error::Invalid("Discord application id"))?;
        let key = crypto::key(&config.public_key)?;
        // A secret that could not travel in a header is a configuration error.
        if config
            .gateway_secret
            .as_deref()
            .is_some_and(|secret| !printable(secret))
        {
            return Err(Error::Invalid("Discord gateway secret"));
        }
        let gateway_secret = config.gateway_secret;
        // The bot token is sent per request, never as a default header: CDN
        // downloads must not carry it.
        let client = Client::builder()
            .user_agent(concat!(
                "DiscordBot (https://github.com/OpenCompanyApp/opencompany, ",
                env!("CARGO_PKG_VERSION"),
                ")"
            ))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| Error::Transport)?;
        Ok(Self {
            client,
            // Accept an origin with or without a trailing slash, so paths never double it.
            api_base: base_url(config.api_base.as_str())?,
            attachment_base: base_url(config.attachment_base.as_str())?,
            bot_token: config.bot_token,
            application_id: config.application_id,
            key,
            gateway_secret,
            limits: config.file_limits,
            buckets: Mutex::new(BTreeMap::new()),
            global_rate_limit: Mutex::new(None),
        })
    }

    /// Check the bot token with a read-only request. This is separate from
    /// construction so self-hosted application boot never phones out.
    pub async fn identity(&self) -> Result<BotUser, Error> {
        let response = self
            .client
            .get(self.url("/users/@me")?)
            .header(AUTHORIZATION, self.authorization())
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        let body = self.response(response).await?;
        let body = body
            .filter(|body| body.is_object())
            .ok_or(Error::InvalidResponse)?;
        Ok(BotUser {
            id: required(&body["id"])?,
            username: body["username"].as_str().unwrap_or_default().to_owned(),
        })
    }

    /// Construct the same request used for delivery without credentials or
    /// I/O. An upload yields the `payload_json` object that accompanies the
    /// multipart file. Interaction acknowledgements contain a secret in the
    /// URL and are available through delivery only.
    pub fn prepare(&self, operation: &Outbound<'_>) -> Result<DiscordCall, Error> {
        if matches!(operation, Outbound::Acknowledge { .. }) {
            return Err(Error::Unsupported(
                "preparing a Discord interaction acknowledgement",
            ));
        }
        plan(&self.application_id, operation).map(|planned| planned.call)
    }

    /// The interaction token of a normalized interaction event. Slash
    /// commands carry it only here; button events also expose it as their
    /// `interaction_id`.
    pub fn interaction_token(event: &Event) -> Option<&str> {
        event
            .payload
            .get("token")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
    }

    /// Construct the reaction request without I/O. `emoji` is a Unicode emoji
    /// or `name:id` for a custom one.
    pub fn prepare_reaction(
        &self,
        message: &MessageRef,
        emoji: &str,
        add: bool,
    ) -> Result<DiscordCall, Error> {
        reaction(message, emoji, add)
    }

    /// Add the bot's reaction to a message.
    pub async fn react(&self, message: &MessageRef, emoji: &str) -> Result<Delivered, Error> {
        self.send(&reaction(message, emoji, true)?).await?;
        Ok(Delivered::Done)
    }

    /// Remove the bot's own reaction from a message.
    pub async fn unreact(&self, message: &MessageRef, emoji: &str) -> Result<Delivered, Error> {
        self.send(&reaction(message, emoji, false)?).await?;
        Ok(Delivered::Done)
    }

    /// Start a thread attached to a message. The returned destination
    /// addresses the thread; its parent is the message's channel.
    pub async fn start_thread(
        &self,
        message: &MessageRef,
        name: &str,
    ) -> Result<Destination, Error> {
        let call = DiscordCall {
            method: "POST",
            path: format!(
                "/channels/{}/messages/{}/threads",
                target(&message.destination)?,
                snowflake(&message.id)?
            ),
            json: json!({ "name": thread_name(name)? }),
        };
        let id = self.created(&call).await?;
        Ok(Destination {
            thread: Some(id),
            ..message.destination.clone()
        })
    }

    /// Create a thread on a channel. Announcement threads require an
    /// announcement channel; private threads require no announcement channel.
    pub async fn create_thread(
        &self,
        channel: &Destination,
        name: &str,
        kind: ThreadKind,
    ) -> Result<Destination, Error> {
        let call = DiscordCall {
            method: "POST",
            path: format!("/channels/{}/threads", snowflake(&channel.channel)?),
            json: json!({
                "name": thread_name(name)?,
                "type": match kind {
                    ThreadKind::Announcement => ANNOUNCEMENT_THREAD,
                    ThreadKind::Public => PUBLIC_THREAD,
                    ThreadKind::Private => PRIVATE_THREAD,
                },
            }),
        };
        let id = self.created(&call).await?;
        Ok(Destination {
            thread: Some(id),
            ..channel.clone()
        })
    }

    /// Open a direct message channel with a user. The returned destination
    /// is what sends to that user need.
    pub async fn open_dm(&self, user_id: &str) -> Result<Destination, Error> {
        let call = DiscordCall {
            method: "POST",
            path: "/users/@me/channels".into(),
            json: json!({ "recipient_id": snowflake(user_id)? }),
        };
        let id = self.created(&call).await?;
        Ok(Destination {
            channel: id,
            thread: None,
            kind: ConversationKind::Direct,
        })
    }

    /// Post a follow-up after completing the original deferred response.
    /// The interaction token alone authorizes it for fifteen minutes. Discord
    /// can use the first follow-up to complete an unanswered type 5 deferral.
    pub async fn follow_up(&self, token: &str, content: &Content) -> Result<MessageRef, Error> {
        let call = DiscordCall {
            method: "POST",
            path: format!("/webhooks/{}/{}", self.application_id, token_path(token)?),
            json: message_body(content, SendOptions::default())?,
        };
        self.webhook(&call).await
    }

    /// Replace the deferred response with new content. For a slash command it
    /// replaces the "thinking" state; for a component it replaces the content
    /// of the message the component is attached to.
    pub async fn edit_original(&self, token: &str, content: &Content) -> Result<MessageRef, Error> {
        let call = DiscordCall {
            method: "PATCH",
            path: format!(
                "/webhooks/{}/{}/messages/@original",
                self.application_id,
                token_path(token)?
            ),
            json: edit_body(content)?,
        };
        self.webhook(&call).await
    }

    /// Last observation per bucket identifier. Discord can reuse an identifier
    /// across top-level resources, so this snapshot is diagnostic only.
    pub fn rate_limits(&self) -> BTreeMap<String, RateLimit> {
        self.buckets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Most recent global 429 across this connection, including bucketless
    /// responses. An observation can outlive its delay, so it is diagnostic.
    pub fn global_rate_limit(&self) -> Option<RateLimit> {
        self.global_rate_limit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// One bot-authenticated JSON request. Returns the JSON object Discord
    /// answered with, or nothing for the 204 of reactions, deletes and typing.
    async fn send(&self, call: &DiscordCall) -> Result<Option<Value>, Error> {
        let mut request = self
            .client
            .request(method(call.method)?, self.url(&call.path)?)
            .header(AUTHORIZATION, self.authorization());
        if !call.json.is_null() {
            request = request.json(&call.json);
        }
        let response = request.send().await.map_err(|_| Error::Transport)?;
        Ok(Self::object(self.response(response).await?))
    }

    /// Follow-up webhooks are authorized by the interaction token in the path
    /// alone, so the bot token is never sent to them.
    async fn webhook(&self, call: &DiscordCall) -> Result<MessageRef, Error> {
        let mut request = self
            .client
            .request(method(call.method)?, self.url(&call.path)?);
        if !call.json.is_null() {
            request = request.json(&call.json);
        }
        let response = request.send().await.map_err(|_| Error::Transport)?;
        let body = Self::object(self.response(response).await?).ok_or(Error::InvalidResponse)?;
        Ok(MessageRef {
            destination: Destination {
                channel: required(&body["channel_id"])?,
                thread: None,
                // The response does not say whether the channel is a DM.
                kind: ConversationKind::Unknown,
            },
            id: required(&body["id"])?,
        })
    }

    /// The id of the channel a thread or DM request created.
    async fn created(&self, call: &DiscordCall) -> Result<String, Error> {
        let body = self.send(call).await?.ok_or(Error::InvalidResponse)?;
        required(&body["id"])
    }

    /// Send a planned operation and turn Discord's reply into a delivery result.
    async fn execute(&self, planned: Planned<'_>) -> Result<Delivered, Error> {
        let body = match planned.bytes {
            Some((name, data)) if self.fits(data) => self.upload(&planned.call, name, data).await?,
            Some(_) => return Err(Error::Invalid("Discord upload limit")),
            None => self.send(&planned.call).await?,
        };
        match planned.target {
            Some(destination) => {
                let body = body.ok_or(Error::InvalidResponse)?;
                Ok(Delivered::Message(MessageRef {
                    destination,
                    id: required(&body["id"])?,
                }))
            }
            None => Ok(Delivered::Done),
        }
    }

    /// Attach only caller-provided bytes. This path never opens local files.
    async fn upload(
        &self,
        call: &DiscordCall,
        name: &str,
        data: &[u8],
    ) -> Result<Option<Value>, Error> {
        let form = multipart::Form::new()
            .part(
                "files[0]",
                multipart::Part::bytes(data.to_vec()).file_name(name.to_owned()),
            )
            .text("payload_json", call.json.to_string());
        let response = self
            .client
            .post(self.url(&call.path)?)
            .header(AUTHORIZATION, self.authorization())
            .multipart(form)
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        Ok(Self::object(self.response(response).await?))
    }

    /// Keep an object response. No body, `null` and lists are not objects.
    fn object(body: Option<Value>) -> Option<Value> {
        body.filter(|body| body.is_object())
    }

    /// Classify one response. Rate-limit signals are returned to the caller's
    /// queue. This client never waits for a bucket or retries a 429.
    async fn response(&self, mut response: reqwest::Response) -> Result<Option<Value>, Error> {
        let status = response.status();
        let headers = std::mem::take(response.headers_mut());
        if status == StatusCode::TOO_MANY_REQUESTS {
            // A missing or unreadable body still leaves a usable 429 and headers.
            let body = response.json::<Value>().await.ok();
            let limit = RateLimit::from_429(&headers, body.as_ref());
            let retry_after = limit.retry_after;
            self.remember_rate_limit(limit);
            return Err(Error::RateLimited { retry_after });
        }
        if let Some(limit) = RateLimit::parse(&headers) {
            self.remember_rate_limit(limit);
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err(Error::Unauthorized);
        }
        if status == StatusCode::SERVICE_UNAVAILABLE
            && let Some(delay) = rate_limit::retry_after_header(&headers)
        {
            return Err(Error::RateLimited {
                retry_after: Some(delay),
            });
        }
        if !status.is_success() {
            return Err(Error::Rejected {
                code: status.as_u16(),
            });
        }
        let bytes = response.bytes().await.map_err(|_| Error::Transport)?;
        Ok(serde_json::from_slice::<Value>(&bytes).ok())
    }

    /// Retain the latest observation per bucket and preserve global responses
    /// separately because Discord usually omits their bucket identifier.
    fn remember_rate_limit(&self, limit: RateLimit) {
        if limit.global {
            *self
                .global_rate_limit
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(limit.clone());
        }
        if let Some(bucket) = limit.bucket.clone() {
            self.buckets
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(bucket, limit);
        }
    }

    fn fits(&self, data: &[u8]) -> bool {
        self.limits
            .upload
            .is_none_or(|max| u64::try_from(data.len()).is_ok_and(|len| len <= max))
    }

    fn authorization(&self) -> String {
        format!("Bot {}", self.bot_token)
    }

    /// A URL serializer prints the root path with its slash; trimming it keeps
    /// a configured origin with or without a trailing slash equivalent.
    fn url(&self, path: &str) -> Result<Url, Error> {
        let base = self.api_base.as_str().trim_end_matches('/');
        Url::parse(&format!("{base}{path}")).map_err(|_| Error::InvalidResponse)
    }

    /// The CDN URL of an attachment, or an error for anything that is not on
    /// the trusted attachment origin. Signed CDN URLs need no authorization.
    fn attachment_url(&self, value: &str) -> Result<Url, Error> {
        let url = Url::parse(value).map_err(|_| Error::Invalid("Discord attachment URL"))?;
        if url.origin() != self.attachment_base.origin()
            || !url.path().starts_with(self.attachment_base.path())
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(Error::Invalid("Discord attachment URL"));
        }
        Ok(url)
    }
}

/// Validate and plan a request without taking credentials or performing I/O.
fn plan<'a>(application_id: &str, operation: &Outbound<'a>) -> Result<Planned<'a>, Error> {
    match operation {
        Outbound::Send {
            to,
            content,
            options,
        } => {
            let call = DiscordCall {
                method: "POST",
                path: format!("/channels/{}/messages", target(to)?),
                json: message_body(content, *options)?,
            };
            Ok(Planned {
                call,
                // Match ergonomics bind reference fields as double references.
                target: Some((*to).clone()),
                bytes: None,
            })
        }
        Outbound::Edit { message, content } => {
            let call = DiscordCall {
                method: "PATCH",
                path: format!(
                    "/channels/{}/messages/{}",
                    target(&message.destination)?,
                    snowflake(&message.id)?
                ),
                json: edit_body(content)?,
            };
            Ok(Planned {
                call,
                target: Some(message.destination.clone()),
                bytes: None,
            })
        }
        Outbound::Delete { message } => Ok(Planned {
            call: DiscordCall {
                method: "DELETE",
                path: format!(
                    "/channels/{}/messages/{}",
                    target(&message.destination)?,
                    snowflake(&message.id)?
                ),
                json: Value::Null,
            },
            target: None,
            bytes: None,
        }),
        Outbound::Typing { to } => Ok(Planned {
            call: DiscordCall {
                method: "POST",
                path: format!("/channels/{}/typing", target(to)?),
                json: Value::Null,
            },
            target: None,
            bytes: None,
        }),
        Outbound::Upload {
            to,
            file,
            caption,
            options,
        } => upload(to, file, *caption, *options),
        Outbound::Stream { .. } => Err(Error::Unsupported("Discord streaming")),
        Outbound::Acknowledge {
            interaction_id,
            text,
        } => {
            // The protocol acknowledgement is the deferral returned with the
            // event. Afterwards only its result can be delivered: text that
            // replaces the deferred message.
            let text = text.ok_or(Error::Unsupported("Discord acknowledgement without text"))?;
            let content = render::escape_markdown(text);
            validate_text(&content)?;
            let call = DiscordCall {
                method: "PATCH",
                path: format!(
                    "/webhooks/{application_id}/{}/messages/@original",
                    token_path(interaction_id)?
                ),
                json: json!({ "content": content, "allowed_mentions": { "parse": [] } }),
            };
            Ok(Planned {
                call,
                target: None,
                bytes: None,
            })
        }
    }
}

/// The channel a request addresses: the thread when the destination names
/// one, because a thread is a channel of its own.
fn target(destination: &Destination) -> Result<&str, Error> {
    snowflake(
        destination
            .thread
            .as_deref()
            .unwrap_or(&destination.channel),
    )
}

/// JSON for a created, edited or follow-up message.
fn message_body(content: &Content, options: SendOptions<'_>) -> Result<Value, Error> {
    let mut json = match content {
        Content::Text(_) => {
            let markdown = render::text(content)?;
            validate_text(&markdown)?;
            // Semantic text cannot express a mention, so none is ever parsed.
            json!({ "content": markdown, "allowed_mentions": { "parse": [] } })
        }
        Content::Card(card) => {
            let mut json = json!({ "content": "", "embeds": render::embeds(card)? });
            if let Some(components) = render::components(card)? {
                json["components"] = components;
            }
            json
        }
    };
    // Link previews are off unless asked for. A card carries its own embeds,
    // which the same flag would hide.
    let mut flags = 0;
    if !options.show_link_preview && json.get("embeds").is_none() {
        flags |= SUPPRESS_EMBEDS;
    }
    if options.silent {
        flags |= SUPPRESS_NOTIFICATIONS;
    }
    if flags != 0 {
        json["flags"] = json!(flags);
    }
    if let Some(reply_to) = options.reply_to {
        json["message_reference"] =
            json!({ "message_id": snowflake(reply_to)?, "fail_if_not_exists": false });
    }
    Ok(json)
}

/// Replace the old content and remove any approval buttons or embeds omitted
/// from the new content. Discord otherwise preserves fields absent from a PATCH.
fn edit_body(content: &Content) -> Result<Value, Error> {
    let mut body = message_body(content, SendOptions::default())?;
    if body.get("embeds").is_none() {
        body["embeds"] = json!([]);
    }
    if body.get("components").is_none() {
        body["components"] = json!([]);
    }
    if body.get("flags").is_none() {
        body["flags"] = json!(0);
    }
    Ok(body)
}

fn upload<'a>(
    to: &Destination,
    file: &Upload<'a>,
    caption: Option<&RichText>,
    options: SendOptions<'a>,
) -> Result<Planned<'a>, Error> {
    let (name, data) = match file {
        Upload::Bytes { name, data }
            if !name.is_empty()
                && !name.contains(['/', '\\'])
                && !name.chars().any(char::is_control) =>
        {
            (*name, *data)
        }
        Upload::Bytes { .. } => return Err(Error::Invalid("Discord upload file name")),
        // Discord cannot attach an existing attachment to a new message by id.
        Upload::Existing(_) => return Err(Error::Unsupported("Discord only uploads file bytes")),
    };
    let mut json = json!({ "content": "" });
    if let Some(caption) = caption {
        let markdown = render::render_markdown(caption);
        validate_text(&markdown)?;
        json["content"] = json!(markdown);
        json["allowed_mentions"] = json!({ "parse": [] });
    }
    if let Some(reply_to) = options.reply_to {
        json["message_reference"] =
            json!({ "message_id": snowflake(reply_to)?, "fail_if_not_exists": false });
    }
    let mut flags = 0;
    if !options.show_link_preview {
        flags |= SUPPRESS_EMBEDS;
    }
    if options.silent {
        flags |= SUPPRESS_NOTIFICATIONS;
    }
    if flags != 0 {
        json["flags"] = json!(flags);
    }
    Ok(Planned {
        call: DiscordCall {
            method: "POST",
            path: format!("/channels/{}/messages", target(to)?),
            json,
        },
        target: Some(to.clone()),
        bytes: Some((name, data)),
    })
}

fn reaction(message: &MessageRef, emoji: &str, add: bool) -> Result<DiscordCall, Error> {
    if emoji.is_empty() || emoji.len() > 128 || emoji.chars().any(char::is_whitespace) {
        return Err(Error::Invalid("Discord emoji"));
    }
    Ok(DiscordCall {
        method: if add { "PUT" } else { "DELETE" },
        path: format!(
            "/channels/{}/messages/{}/reactions/{}/@me",
            target(&message.destination)?,
            snowflake(&message.id)?,
            url_encode(emoji)
        ),
        json: Value::Null,
    })
}

/// PHP's `urlencode`: unreserved bytes stay, a space becomes `+` and every
/// other byte is percent-encoded, which is how Discord addresses an emoji.
fn url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 3);
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(byte as char),
            b' ' => out.push('+'),
            byte => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn thread_name(name: &str) -> Result<&str, Error> {
    let name = name.trim();
    if name.is_empty() || render::units(name) > 100 {
        return Err(Error::Invalid("Discord thread name"));
    }
    Ok(name)
}

fn validate_text(text: &str) -> Result<(), Error> {
    if text.trim().is_empty() || render::units(text) > TEXT_MAX {
        return Err(Error::Invalid("Discord text length"));
    }
    Ok(())
}

/// Discord IDs are decimal snowflakes. Checking the shape is what keeps a
/// caller-supplied id from altering a request path.
fn snowflake(id: &str) -> Result<&str, Error> {
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Error::Invalid("Discord snowflake"));
    }
    Ok(id)
}

/// An interaction token sits in a path segment. Anything that could end the
/// segment or redirect the request elsewhere is rejected.
fn token_path(value: &str) -> Result<&str, Error> {
    if value.len() < 16
        || value.len() > 512
        || !value
            .bytes()
            .all(|byte| (0x21..=0x7e).contains(&byte) && !b"/\\?#%".contains(&byte))
    {
        return Err(Error::Invalid("Discord interaction token"));
    }
    Ok(value)
}

fn printable(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && value.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
}

fn required(value: &Value) -> Result<String, Error> {
    value
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or(Error::InvalidResponse)
}

fn method(name: &str) -> Result<reqwest::Method, Error> {
    reqwest::Method::from_bytes(name.as_bytes()).map_err(|_| Error::InvalidResponse)
}

/// Accept an absolute http(s) origin without credentials, query or fragment.
fn base_url(text: &str) -> Result<Url, Error> {
    let mut url = Url::parse(text).map_err(|_| Error::Invalid("Discord API origin"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::Invalid("Discord API origin"));
    }
    url.path_segments_mut()
        .map_err(|_| Error::Invalid("Discord API origin"))?
        .pop_if_empty();
    Ok(url)
}

#[async_trait]
impl Adapter for Discord {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            send: true,
            // A thread is a channel of its own, addressed through `Destination::thread`.
            threads: Threads::Topics,
            edit: true,
            delete: true,
            typing: true,
            buttons: true,
            dialect: Dialect::DiscordMarkdown,
            max_text: Some(TEXT_MAX),
            // A caption is ordinary message content.
            max_caption: Some(TEXT_MAX),
            upload_files: true,
            download_files: true,
            files: self.limits,
            streaming: Streaming::None,
        }
    }

    async fn verify_and_parse(&self, request: Webhook<'_>) -> Result<Inbound, Error> {
        inbound::receive(
            request,
            inbound::Trust {
                key: &self.key,
                gateway_secret: self.gateway_secret.as_deref(),
            },
        )
    }

    fn render(&self, text: &RichText) -> String {
        render::render_markdown(text)
    }

    async fn deliver(&self, operation: Outbound<'_>) -> Result<Delivered, Error> {
        let planned = plan(&self.application_id, &operation)?;
        // Follow-up webhooks are authorized by the token in the path alone.
        if planned.call.path.starts_with("/webhooks/") {
            return self.webhook(&planned.call).await.map(Delivered::Message);
        }
        self.execute(planned).await
    }

    async fn download(&self, file: &FileRef, max_bytes: u64) -> Result<Vec<u8>, Error> {
        let max_bytes = max_bytes.min(self.limits.download.unwrap_or(u64::MAX));
        if file.size.is_some_and(|size| size > max_bytes) {
            return Err(Error::Invalid("Discord download limit"));
        }
        let mut response = self
            .client
            .get(self.attachment_url(&file.file_id)?)
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(Error::RateLimited {
                retry_after: rate_limit::retry_after(response.headers(), None),
            });
        }
        if !status.is_success() {
            return Err(Error::Rejected {
                code: status.as_u16(),
            });
        }
        if response
            .content_length()
            .is_some_and(|length| length > max_bytes)
        {
            return Err(Error::Invalid("Discord download limit"));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
            // Bound the transfer while it streams, not only from its header.
            if u64::try_from(bytes.len() + chunk.len()).is_ok_and(|length| length > max_bytes) {
                return Err(Error::Invalid("Discord download limit"));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn php_urlencode_and_path_safety() {
        assert_eq!(url_encode("👍"), "%F0%9F%91%8D");
        assert_eq!(
            url_encode("party:7200000000000000001"),
            "party%3A7200000000000000001"
        );
        assert_eq!(url_encode("a b-c_d.e"), "a+b-c_d.e");
        assert_eq!(snowflake("3100000000000000001"), Ok("3100000000000000001"));
        assert!(snowflake("../users").is_err());
        assert!(token_path("fixture-interaction-token").is_ok());
        assert!(token_path("short").is_err());
        assert!(token_path("fixture-interaction-token/../../x").is_err());
    }

    #[test]
    fn base_urls_reject_credentials_and_queries() {
        assert!(base_url("https://discord.com/api/v10").is_ok());
        assert!(base_url("https://discord.com/api/v10/").is_ok());
        assert!(base_url("https://user:pass@discord.com/api").is_err());
        assert!(base_url("https://discord.com/api?x=1").is_err());
        assert!(base_url("ftp://discord.com").is_err());
    }

    #[test]
    fn plan_routes_to_the_thread_and_rejects_unsendable_operations() {
        let application_id = "1100000000000000001";
        let channel = Destination {
            channel: "3100000000000000001".into(),
            thread: None,
            kind: ConversationKind::Group,
        };
        let in_thread = Destination {
            thread: Some("3100000000000000002".into()),
            ..channel.clone()
        };
        let message = MessageRef {
            destination: channel.clone(),
            id: "1300000000000000001".into(),
        };
        let content = Content::Text(RichText::text("Hello"));
        let call = |operation| plan(application_id, &operation).map(|planned| planned.call);
        assert_eq!(
            call(Outbound::Typing { to: &in_thread }).unwrap().path,
            "/channels/3100000000000000002/typing"
        );
        assert_eq!(
            call(Outbound::Delete { message: &message }).unwrap(),
            DiscordCall {
                method: "DELETE",
                path: "/channels/3100000000000000001/messages/1300000000000000001".into(),
                json: Value::Null,
            }
        );
        let reply = Outbound::Send {
            to: &channel,
            content: &content,
            options: SendOptions {
                reply_to: Some("not an id"),
                ..SendOptions::default()
            },
        };
        assert!(matches!(
            call(reply),
            Err(Error::Invalid("Discord snowflake"))
        ));
        let draft = RichText::text("x");
        assert_eq!(
            call(Outbound::Stream {
                to: &channel,
                id: "1",
                phase: crate::StreamPhase::Draft,
                text: &draft,
            }),
            Err(Error::Unsupported("Discord streaming"))
        );
        let acknowledge = Outbound::Acknowledge {
            interaction_id: "fixture-interaction-token",
            text: Some("Approved *once* @Iris"),
        };
        assert_eq!(
            call(acknowledge).unwrap(),
            DiscordCall {
                method: "PATCH",
                path: "/webhooks/1100000000000000001/fixture-interaction-token/messages/@original"
                    .into(),
                json: json!({ "content": "Approved \\*once\\* \\@Iris", "allowed_mentions": { "parse": [] } }),
            }
        );
        assert_eq!(
            call(Outbound::Acknowledge {
                interaction_id: "fixture-interaction-token",
                text: None,
            }),
            Err(Error::Unsupported("Discord acknowledgement without text"))
        );
    }

    #[test]
    fn delivery_options_become_flags_and_reference() {
        let content = Content::Text(RichText::text("See https://example.test"));
        assert_eq!(
            message_body(&content, SendOptions::default()).unwrap(),
            json!({ "content": "See https://example.test", "allowed_mentions": { "parse": [] }, "flags": 4 })
        );
        assert_eq!(
            message_body(
                &content,
                SendOptions {
                    reply_to: Some("1300000000000000000"),
                    silent: true,
                    show_link_preview: true,
                },
            )
            .unwrap(),
            json!({
                "content": "See https://example.test",
                "allowed_mentions": { "parse": [] },
                "flags": 4096,
                "message_reference": { "message_id": "1300000000000000000", "fail_if_not_exists": false },
            })
        );
        assert_eq!(
            message_body(
                &Content::Text(RichText::text("   ")),
                SendOptions::default()
            ),
            Err(Error::Invalid("Discord text length"))
        );
    }
}
