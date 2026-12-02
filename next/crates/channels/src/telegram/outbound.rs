//! Prepare and deliver Bot API calls. Preparation is side-effect-free so the
//! app can validate card payloads before putting authorized sends on its queue.

use std::{path::Path, time::Duration};

use async_trait::async_trait;
use frankenstein::{
    AsyncTelegramApi, ParseMode,
    client_reqwest::Bot,
    methods::GetFileParams,
    response::{ErrorResponse, MethodResponse},
    types::{BotFullInfo, ChatAction},
};
use reqwest::{Client, Url, multipart};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    Adapter, Capabilities, ConversationKind, Delivered, Destination, Dialect, Error, FileLimits,
    FileRef, Inbound, MessageRef, Outbound, RichText, SendOptions, StreamPhase, Streaming, Threads,
    Upload, Webhook,
};

use super::{inbound, render};

const TEXT_MAX: usize = 4096;
const CAPTION_MAX: usize = 1024;

/// Trusted connection configuration. This type intentionally omits Debug.
pub struct Config {
    pub bot_token: String,
    pub webhook_secret: String,
    pub api_base: Url,
    /// Optional split file base, including its /file path if applicable.
    pub file_base: Option<Url>,
    pub file_limits: FileLimits,
}

impl Config {
    /// Configure the hosted API and its standard limits.
    pub fn hosted(bot_token: String, webhook_secret: String) -> Result<Self, Error> {
        Ok(Self {
            bot_token,
            webhook_secret,
            api_base: Url::parse("https://api.telegram.org")
                .map_err(|_| Error::Invalid("Telegram API origin"))?,
            file_base: None,
            file_limits: FileLimits {
                upload: Some(50 * 1024 * 1024),
                download: Some(20 * 1024 * 1024),
            },
        })
    }
}

/// Configured Telegram connection. Construct once and reuse across queue jobs.
/// The Bot client's URLs contain the token, so they are excluded from Debug.
pub struct Telegram {
    api: Bot,
    webhook_secret: String,
    file_url: Url,
    limits: FileLimits,
}

/// A side-effect-free Bot API call with the method and JSON parameters.
#[derive(Debug, Serialize)]
pub struct BotApiCall {
    pub method: &'static str,
    pub payload: Value,
}

/// Safe webhook metadata for connection checks and setup. Telegram's error
/// text and other provider fields never cross the adapter boundary.
pub struct WebhookStatus {
    /// Valid endpoint URL without credentials, a query, or a fragment.
    pub url: Option<String>,
    /// Telegram's reported pending count, when available and in range.
    pub pending: Option<i32>,
}

impl Telegram {
    /// Construct a fail-closed client with bounded timeouts and redirects disabled.
    pub fn new(config: Config) -> Result<Self, Error> {
        if config.webhook_secret.is_empty()
            || config.webhook_secret.len() > 256
            || !config
                .webhook_secret
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        {
            return Err(Error::Invalid("Telegram webhook secret"));
        }
        let (bot_id, secret) = config
            .bot_token
            .split_once(':')
            .ok_or(Error::Invalid("Telegram bot token"))?;
        if bot_id.is_empty()
            || !bot_id.bytes().all(|c| c.is_ascii_digit())
            || secret.is_empty()
            || !secret
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        {
            return Err(Error::Invalid("Telegram bot token"));
        }
        let bot_path = format!("bot{}", config.bot_token);
        let mut file_url = match config.file_base {
            Some(url) => url,
            None => {
                let mut url = config.api_base.clone();
                append_path(&mut url, "file")?;
                url
            }
        };
        append_path(&mut file_url, &bot_path)?;
        let mut api_url = config.api_base;
        append_path(&mut api_url, &bot_path)?;
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| Error::Transport)?;
        let api = Bot::builder()
            .api_url(api_url.as_str())
            .client(client)
            .build();
        Ok(Self {
            api,
            webhook_secret: config.webhook_secret,
            file_url,
            limits: config.file_limits,
        })
    }

    /// Check the bot token with a read-only Bot API request. This is separate
    /// from startup so self-hosted application boot never phones out.
    pub async fn identity(&self) -> Result<BotFullInfo, Error> {
        let response = self.api.get_me().await.map_err(classify_sdk)?;
        if response.ok {
            Ok(response.result)
        } else {
            Err(Error::InvalidResponse)
        }
    }

    /// Return the fields needed to compare and display the registered endpoint.
    pub async fn webhook_status(&self) -> Result<WebhookStatus, Error> {
        let info = self
            .send_json(&BotApiCall {
                method: "getWebhookInfo",
                payload: json!({}),
            })
            .await
            .map_err(Failure::into_error)?;
        if !info.is_object() {
            return Err(Error::InvalidResponse);
        }
        let token = self
            .file_url
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .and_then(|segment| segment.strip_prefix("bot"));
        let url = info["url"].as_str().filter(|value| {
            Url::parse(value).is_ok_and(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && !value.contains(&self.webhook_secret)
                    && !token.is_some_and(|token| value.contains(token))
            })
        });
        Ok(WebhookStatus {
            url: url.map(str::to_owned),
            pending: info["pending_update_count"]
                .as_u64()
                .and_then(|count| count.try_into().ok()),
        })
    }

    /// Register the installation's webhook with the configured shared secret.
    /// The caller authorizes this provider change and selects the public URL.
    pub async fn register_webhook(&self, url: &Url, updates: &[&str]) -> Result<(), Error> {
        self.apply_setting(
            "setWebhook",
            json!({
                "url": url.as_str(),
                "allowed_updates": updates,
                "secret_token": self.webhook_secret,
            }),
        )
        .await
    }

    /// Synchronize the application's own command names and help text.
    pub async fn sync_commands(&self, commands: &[(&str, &str)]) -> Result<(), Error> {
        let commands: Vec<Value> = commands
            .iter()
            .map(|(command, description)| {
                json!({
                    "command": command,
                    "description": description,
                })
            })
            .collect();
        self.apply_setting("setMyCommands", json!({"commands": commands}))
            .await
    }

    async fn apply_setting(&self, method: &'static str, payload: Value) -> Result<(), Error> {
        let result = self
            .send_json(&BotApiCall { method, payload })
            .await
            .map_err(Failure::into_error)?;
        if result == Value::Bool(true) {
            Ok(())
        } else {
            Err(Error::InvalidResponse)
        }
    }

    /// Construct the same JSON payload used for delivery. Byte uploads expose
    /// only their accompanying fields because the file body is multipart.
    pub fn prepare(&self, operation: &Outbound<'_>) -> Result<BotApiCall, Error> {
        prepare(operation).map(|prepared| prepared.call)
    }

    /// Make a single HTTP request. A format-only rejection can be retried safely
    /// without markup. A timeout is ambiguous and is returned to the caller.
    async fn execute(&self, prepared: Prepared<'_>) -> Result<Delivered, Error> {
        let Prepared {
            mut call,
            target,
            fallback,
            bytes,
        } = prepared;
        let result = if let Some((name, data)) = bytes {
            self.send_multipart(&call, name, data).await
        } else {
            self.send_json(&call).await
        };
        let result = match result {
            Err(Failure::BadEntities) if fallback.is_some() => {
                let plain = fallback.ok_or(Error::InvalidResponse)?;
                // Preserve authorization-independent routing and keyboard fields on fallback.
                let text_field = if call.method == "sendDocument" {
                    "caption"
                } else {
                    "text"
                };
                validate_length(
                    &plain,
                    if text_field == "caption" {
                        CAPTION_MAX
                    } else {
                        TEXT_MAX
                    },
                    false,
                )?;
                call.payload[text_field] = Value::String(plain);
                if let Some(params) = call.payload.as_object_mut() {
                    params.remove("parse_mode");
                }
                if let Some((name, data)) = bytes {
                    self.send_multipart(&call, name, data).await
                } else {
                    self.send_json(&call).await
                }
            }
            Err(Failure::NotModified) if call.method == "editMessageText" => {
                return Ok(Delivered::Message(target.ok_or(Error::InvalidResponse)?));
            }
            result => result,
        }
        .map_err(Failure::into_error)?;

        if let Some(mut target) = target {
            let id = result["message_id"]
                .as_i64()
                .ok_or(Error::InvalidResponse)?;
            target.id = id.to_string();
            Ok(Delivered::Message(target))
        } else if result == Value::Bool(true) {
            Ok(Delivered::Done)
        } else {
            Err(Error::InvalidResponse)
        }
    }

    /// Use the Frankenstein client for JSON calls, retaining PHP's nested JSON
    /// parameters. Decode an envelope first, so an HTTP 200 / ok:false is handled.
    async fn send_json(&self, call: &BotApiCall) -> Result<Value, Failure> {
        let result = self
            .api
            .request(call.method, Some(&call.payload))
            .await
            .map_err(Failure::from_sdk)?;
        decode(result)
    }

    /// Attach only caller-provided bytes. This path never opens local filenames.
    async fn send_multipart(
        &self,
        call: &BotApiCall,
        name: &str,
        data: &[u8],
    ) -> Result<Value, Failure> {
        let params = call.payload.as_object().ok_or(Error::InvalidResponse)?;
        let mut form = multipart::Form::new();
        for (key, value) in params {
            form = form.text(
                key.clone(),
                value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned),
            );
        }
        let file = multipart::Part::bytes(data.to_vec()).file_name(name.to_owned());
        let response = self
            .api
            .client
            .post(format!("{}/{}", self.api.api_url, call.method))
            .multipart(form.part("document", file))
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        let status = response.status();
        let retry = header_retry_after(&response);
        let body = response.json().await;
        http_result(status, retry, body)
    }
}

/// Internal formatting failure markers preserve safe retry behavior without
/// passing provider descriptions, URLs or payloads into app logs.
enum Failure {
    Public(Error),
    NotModified,
    BadEntities,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Public(error)
    }
}

impl Failure {
    fn into_error(self) -> Error {
        match self {
            Self::Public(error) => error,
            Self::NotModified | Self::BadEntities => Error::Rejected { code: 400 },
        }
    }

    fn from_sdk(error: frankenstein::Error) -> Self {
        match error {
            frankenstein::Error::Api(error) => classify(error),
            frankenstein::Error::HttpReqwest(_) => Error::Transport.into(),
            _ => Error::InvalidResponse.into(),
        }
    }
}

fn classify_sdk(error: frankenstein::Error) -> Error {
    Failure::from_sdk(error).into_error()
}

fn classify(error: ErrorResponse) -> Failure {
    let code = u16::try_from(error.error_code).unwrap_or(500);
    let retry = error.parameters.and_then(|p| p.retry_after);
    if code == 429 || retry.is_some_and(|s| s > 0) {
        Error::RateLimited {
            retry_after: Some(Duration::from_secs(retry.unwrap_or(1).max(1).into())),
        }
        .into()
    } else if code == 400
        && error
            .description
            .to_ascii_lowercase()
            .contains("message is not modified")
    {
        Failure::NotModified
    } else if code == 400 && error.description.contains("can't parse entities") {
        Failure::BadEntities
    } else {
        Error::Rejected { code }.into()
    }
}

fn decode(value: Value) -> Result<Value, Failure> {
    if value["ok"] == true {
        let response: MethodResponse<Value> =
            serde_json::from_value(value).map_err(|_| Error::InvalidResponse)?;
        Ok(response.result)
    } else {
        let error = serde_json::from_value(value).map_err(|_| Error::InvalidResponse)?;
        Err(classify(error))
    }
}

/// Classify upload status even when a proxy emits a non-JSON 429.
fn http_result(
    status: reqwest::StatusCode,
    retry: Option<Duration>,
    body: Result<Value, reqwest::Error>,
) -> Result<Value, Failure> {
    match (status, body) {
        (status, Ok(value)) if status.is_success() || value["ok"] == false => decode(value),
        (reqwest::StatusCode::TOO_MANY_REQUESTS, _) => {
            Err(Error::RateLimited { retry_after: retry }.into())
        }
        (status, _) if !status.is_success() => Err(Error::Rejected {
            code: status.as_u16(),
        }
        .into()),
        _ => Err(Error::InvalidResponse.into()),
    }
}

fn header_retry_after(response: &reqwest::Response) -> Option<Duration> {
    response
        .headers()
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .parse::<u64>()
        .ok()
        .map(|delay| Duration::from_secs(delay.max(1)))
}

/// Planned call and the result/routing information kept out of its wire payload.
struct Prepared<'a> {
    call: BotApiCall,
    target: Option<MessageRef>,
    fallback: Option<String>,
    bytes: Option<(&'a str, &'a [u8])>,
}

impl<'a> Prepared<'a> {
    fn new(method: &'static str, payload: Value) -> Self {
        Self {
            call: BotApiCall { method, payload },
            target: None,
            fallback: None,
            bytes: None,
        }
    }

    fn message(mut self, to: &Destination, fallback: String) -> Self {
        self.target = Some(MessageRef {
            destination: to.clone(),
            id: String::new(),
        });
        self.fallback = Some(fallback);
        self
    }
}

/// Validate and plan a request without taking credentials or performing I/O.
fn prepare<'a>(operation: &Outbound<'a>) -> Result<Prepared<'a>, Error> {
    match operation {
        Outbound::Send {
            to,
            content,
            options,
        } => {
            let (html, plain, keyboard) = rendered(content)?;
            let mut payload =
                json!({ "chat_id": channel(to)?, "text": html, "parse_mode": ParseMode::Html });
            apply_route(&mut payload, to, true)?;
            apply_options(&mut payload, *options, true)?;
            if let Some(keyboard) = keyboard {
                payload["reply_markup"] = Value::String(keyboard.to_string());
            }
            Ok(Prepared::new("sendMessage", payload).message(to, plain))
        }
        Outbound::Edit { message, content } => {
            let (html, plain, keyboard) = rendered(content)?;
            let mut payload = json!({ "chat_id": channel(&message.destination)?, "message_id": message_id(&message.id)?, "text": html, "parse_mode": ParseMode::Html });
            apply_options(&mut payload, SendOptions::default(), true)?;
            if let Some(keyboard) = keyboard {
                payload["reply_markup"] = Value::String(keyboard.to_string());
            }
            let mut prepared =
                Prepared::new("editMessageText", payload).message(&message.destination, plain);
            prepared.target = Some((*message).clone());
            Ok(prepared)
        }
        Outbound::Delete { message } => Ok(Prepared::new(
            "deleteMessage",
            json!({
                "chat_id": channel(&message.destination)?, "message_id": message_id(&message.id)?,
            }),
        )),
        Outbound::Typing { to } => {
            let mut payload = json!({ "chat_id": channel(to)?, "action": ChatAction::Typing });
            apply_route(&mut payload, to, false)?;
            Ok(Prepared::new("sendChatAction", payload))
        }
        Outbound::Upload {
            to,
            file,
            caption,
            options,
        } => prepare_upload(to, file, *caption, *options),
        Outbound::Stream {
            to,
            id,
            phase,
            text,
        } => {
            if *phase != StreamPhase::Draft || to.kind != ConversationKind::Direct {
                return Err(Error::Unsupported("Telegram drafts require a private chat"));
            }
            let draft_id: i32 = id
                .parse()
                .ok()
                .filter(|n| *n != 0)
                .ok_or(Error::Invalid("Telegram draft id"))?;
            validate_length(&text.plain(), TEXT_MAX, true)?;
            let mut payload = json!({ "chat_id": channel(to)?, "draft_id": draft_id, "text": render::render_html(text), "parse_mode": ParseMode::Html });
            apply_route(&mut payload, to, false)?;
            Ok(Prepared::new("sendMessageDraft", payload))
        }
        Outbound::Acknowledge {
            interaction_id,
            text,
        } => {
            if interaction_id.is_empty() {
                return Err(Error::Invalid("Telegram callback id"));
            }
            let mut payload = json!({ "callback_query_id": interaction_id });
            if let Some(text) = text.filter(|text| !text.is_empty()) {
                validate_length(text, 200, false)?;
                payload["text"] = json!(text);
            }
            Ok(Prepared::new("answerCallbackQuery", payload))
        }
    }
}

fn prepare_upload<'a>(
    to: &Destination,
    file: &Upload<'a>,
    caption: Option<&RichText>,
    options: SendOptions<'_>,
) -> Result<Prepared<'a>, Error> {
    let mut payload = json!({ "chat_id": channel(to)? });
    apply_route(&mut payload, to, true)?;
    apply_options(&mut payload, options, false)?;
    let plain = caption.map(RichText::plain);
    if let Some(caption) = caption {
        validate_length(&caption.plain(), CAPTION_MAX, true)?;
        payload["caption"] = json!(render::render_html(caption));
        payload["parse_mode"] = json!(ParseMode::Html);
    }
    let bytes = match file {
        Upload::Bytes { name, data }
            if !name.is_empty()
                && !name.contains(['/', '\\'])
                && !name.chars().any(char::is_control) =>
        {
            Some((*name, *data))
        }
        Upload::Bytes { .. } => return Err(Error::Invalid("Telegram upload file name")),
        Upload::Existing(file) => {
            // Telegram disallows changing media kinds when reusing a file_id.
            if file.kind != "document" {
                return Err(Error::Unsupported(
                    "Telegram only reuses document IDs for document sends",
                ));
            }
            validate_file_id(&file.file_id)?;
            payload["document"] = json!(file.file_id);
            None
        }
    };
    Ok(Prepared {
        call: BotApiCall {
            method: "sendDocument",
            payload,
        },
        target: Some(MessageRef {
            destination: to.clone(),
            id: String::new(),
        }),
        fallback: plain,
        bytes,
    })
}

fn rendered(content: &crate::Content) -> Result<(String, String, Option<Value>), Error> {
    let (html, plain) = render::render_content(content);
    validate_length(&plain, TEXT_MAX, false)?;
    Ok((html, plain, render::keyboard(content)?))
}

fn validate_length(text: &str, limit: usize, allow_empty: bool) -> Result<(), Error> {
    if (!allow_empty && text.trim().is_empty()) || text.encode_utf16().count() > limit {
        return Err(Error::Invalid("Telegram text length"));
    }
    Ok(())
}

fn channel(to: &Destination) -> Result<&str, Error> {
    if to.channel.parse::<i64>().is_ok_and(|n| n != 0) {
        Ok(&to.channel)
    } else {
        Err(Error::Invalid("Telegram chat id"))
    }
}

fn message_id(id: &str) -> Result<i32, Error> {
    id.parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or(Error::Invalid("Telegram message id"))
}

/// Forum General is represented by topic 1 in PHP and omitted on the wire.
/// Private/broadcast direct-message topics have a separate Bot API parameter.
fn apply_route(payload: &mut Value, to: &Destination, direct_messages: bool) -> Result<(), Error> {
    if let Some(thread) = to.thread.as_deref() {
        if let Some(topic) = thread.strip_prefix("direct:") {
            if !direct_messages {
                return Err(Error::Unsupported(
                    "Telegram direct-message topic for this method",
                ));
            }
            let topic: i64 = topic
                .parse()
                .ok()
                .filter(|n| *n > 0)
                .ok_or(Error::Invalid("Telegram direct-message topic"))?;
            payload["direct_messages_topic_id"] = json!(topic);
        } else {
            let topic = message_id(thread)?;
            if topic != 1 {
                payload["message_thread_id"] = json!(topic);
            }
        }
    }
    Ok(())
}

fn apply_options(
    payload: &mut Value,
    options: SendOptions<'_>,
    link_preview: bool,
) -> Result<(), Error> {
    if let Some(reply) = options.reply_to {
        payload["reply_parameters"] = json!(
            json!({
                "message_id": message_id(reply)?,
                "allow_sending_without_reply": true,
            })
            .to_string()
        );
    }
    if options.silent {
        payload["disable_notification"] = json!(true);
    }
    if link_preview && !options.show_link_preview {
        payload["link_preview_options"] = json!(r#"{"is_disabled":true}"#);
    }
    Ok(())
}

fn append_path(url: &mut Url, segment: &str) -> Result<(), Error> {
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::Invalid("Telegram API origin"));
    }
    url.path_segments_mut()
        .map_err(|_| Error::Invalid("Telegram API origin"))?
        .pop_if_empty()
        .push(segment);
    Ok(())
}

fn validate_file_id(id: &str) -> Result<(), Error> {
    if id.is_empty()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(Error::Invalid("Telegram file id"));
    }
    Ok(())
}

#[async_trait]
impl Adapter for Telegram {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            send: true,
            threads: Threads::Topics,
            edit: true,
            delete: true,
            typing: true,
            buttons: true,
            dialect: Dialect::TelegramHtml,
            max_text: Some(TEXT_MAX),
            max_caption: Some(CAPTION_MAX),
            upload_files: true,
            download_files: true,
            files: self.limits,
            streaming: Streaming::EphemeralDraft,
        }
    }

    async fn verify_and_parse(&self, request: Webhook<'_>) -> Result<Inbound, Error> {
        inbound::receive(request, &self.webhook_secret)
    }

    fn render(&self, text: &RichText) -> String {
        render::render_html(text)
    }

    async fn deliver(&self, operation: Outbound<'_>) -> Result<Delivered, Error> {
        let prepared = prepare(&operation)?;
        if let Some((_, data)) = prepared.bytes
            && self
                .limits
                .upload
                .is_some_and(|max| data.len() as u64 > max)
        {
            return Err(Error::Invalid("Telegram upload limit"));
        }
        self.execute(prepared).await
    }

    async fn download(&self, file: &FileRef, max_bytes: u64) -> Result<Vec<u8>, Error> {
        let cap = self
            .limits
            .download
            .map_or(max_bytes, |hosted| hosted.min(max_bytes));
        validate_file_id(&file.file_id)?;
        if file.size.is_some_and(|size| size > cap) {
            return Err(Error::Invalid("Telegram download limit"));
        }

        let params = GetFileParams::builder().file_id(&file.file_id).build();
        let response = self.api.get_file(&params).await.map_err(classify_sdk)?;
        if !response.ok {
            return Err(Error::InvalidResponse);
        }
        if response.result.file_size.is_some_and(|size| size > cap) {
            return Err(Error::Invalid("Telegram download limit"));
        }
        let path = response.result.file_path.ok_or(Error::InvalidResponse)?;
        let mut url = self.file_url.clone();
        // Keep the entire transfer on the trusted origin, within the bot's file path.
        if path.is_empty() || Path::new(&path).is_absolute() || path.contains('\\') {
            return Err(Error::InvalidResponse);
        }
        for segment in path.split('/') {
            if matches!(segment, "" | "." | "..") {
                return Err(Error::InvalidResponse);
            }
            append_path(&mut url, segment)?;
        }
        let mut response = self
            .api
            .client
            .get(url)
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(Error::RateLimited {
                retry_after: header_retry_after(&response),
            });
        }
        if !response.status().is_success() {
            return Err(Error::Rejected {
                code: response.status().as_u16(),
            });
        }
        if response.content_length().is_some_and(|size| size > cap) {
            return Err(Error::Invalid("Telegram download limit"));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
            if (bytes.len() as u64).saturating_add(chunk.len() as u64) > cap {
                return Err(Error::Invalid("Telegram download limit"));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}
