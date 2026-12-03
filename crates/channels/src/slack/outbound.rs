//! Slack Web API operations for a single bot credential. Response bodies and
//! transport errors are projected to secret-safe shared errors.

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, Request, RequestBuilder, Response, StatusCode, header};
use serde_json::{Value, json};
use url::Url;

use crate::{
    Adapter, Capabilities, Content, Delivered, Destination, Dialect, Error, FileLimits, FileRef,
    Inbound, MessageRef, Outbound, RichText, SendOptions, Streaming, Threads, Upload, Webhook,
};

use super::{inbound, render_card, render_mrkdwn};

const API: &str = "https://slack.com/api/";
const MAX_TEXT: usize = 40_000;

#[cfg(test)]
mod tests;

/// Credentials and optional installation identity supplied by the app. A
/// workspace-scoped route should supply the installed team and bot user IDs.
/// This type deliberately omits Debug so credentials do not enter logs.
pub struct Config {
    pub signing_secret: String,
    pub bot_token: String,
    pub team_id: Option<String>,
    pub bot_user_id: Option<String>,
}

impl Config {
    /// Configure credentials without performing network discovery.
    pub fn new(signing_secret: impl Into<String>, bot_token: impl Into<String>) -> Self {
        Self {
            signing_secret: signing_secret.into(),
            bot_token: bot_token.into(),
            team_id: None,
            bot_user_id: None,
        }
    }
}

/// Slack Events API and Web API client bound to one connection. It never uses
/// interaction response URLs, which can bypass normal destination permissions.
pub struct Slack {
    config: Config,
    client: Client,
    #[cfg(test)]
    mock_origin: Option<Url>,
}

impl Slack {
    /// Build a client that never forwards bearer headers or file bytes via redirects.
    pub fn new(config: Config) -> Result<Self, Error> {
        if config.signing_secret.trim().is_empty() || config.bot_token.trim().is_empty() {
            return Err(Error::Invalid("Slack credentials"));
        }
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|_| Error::Transport)?;
        Ok(Self {
            config,
            client,
            #[cfg(test)]
            mock_origin: None,
        })
    }

    /// Check the bot token with Slack's read-only auth.test method.
    pub async fn bot_user_id(&self) -> Result<String, Error> {
        let response = self.api("auth.test", &json!({})).await?;
        Ok(response_field(&response, "user_id")?.into())
    }

    /// Add or remove a reaction on an already-authorized Slack message.
    /// The caller supplies Slack's emoji name without surrounding colons.
    pub async fn react(&self, message: &MessageRef, emoji: &str, add: bool) -> Result<(), Error> {
        validate_channel(&message.destination)?;
        if message.id.is_empty() || emoji.is_empty() {
            return Err(Error::Invalid("Slack reaction target"));
        }
        let method = if add {
            "reactions.add"
        } else {
            "reactions.remove"
        };
        self.api(
            method,
            &json!({
                "channel": message.destination.channel,
                "timestamp": message.id,
                "name": emoji,
            }),
        )
        .await?;
        Ok(())
    }

    /// Attach the bot credential only to Slack's fixed API origin.
    fn authenticated(&self, method: &str) -> RequestBuilder {
        self.client
            .post(format!("{API}{method}"))
            .bearer_auth(&self.config.bot_token)
    }

    /// Build and send a Slack JSON API call and require the Web API success flag.
    async fn api(&self, method: &str, fields: &Value) -> Result<Value, Error> {
        let response = self
            .execute(self.authenticated(method).json(fields))
            .await?;
        api_result(response).await
    }

    /// Run one request without retrying an ambiguous mutation.
    async fn execute(&self, builder: RequestBuilder) -> Result<Response, Error> {
        let request = builder
            .build()
            .map_err(|_| Error::Invalid("Slack request"))?;
        self.execute_request(request).await
    }

    /// Test fixtures replay the real request path, headers and body on loopback.
    async fn execute_request(&self, request: Request) -> Result<Response, Error> {
        #[cfg(test)]
        let request = if let Some(origin) = &self.mock_origin {
            let mut url = origin.clone();
            url.set_path(request.url().path());
            url.set_query(request.url().query());
            let mut request = request;
            *request.url_mut() = url;
            request
        } else {
            request
        };
        let response = self
            .client
            .execute(request)
            .await
            .map_err(|_| Error::Transport)?;
        check_status(response)
    }

    /// Transfer authorized bytes to the exact Slack upload host and share the
    /// resulting file in the selected destination. Slack returns a file ID
    /// here, so there is no message timestamp to return to the caller.
    async fn upload(
        &self,
        to: &Destination,
        upload: Upload<'_>,
        caption: Option<&RichText>,
        options: SendOptions<'_>,
    ) -> Result<Delivered, Error> {
        validate_channel(to)?;
        let Upload::Bytes { name, data } = upload else {
            return Err(Error::Unsupported("Slack existing file upload"));
        };
        if name.trim().is_empty() || data.is_empty() {
            return Err(Error::Invalid("Slack upload name or length"));
        }
        let caption = caption.map(render_mrkdwn);
        if caption
            .as_ref()
            .is_some_and(|text| text.chars().count() > MAX_TEXT)
        {
            return Err(Error::Invalid("Slack file caption length"));
        }

        // Slack requires form encoding for this method even though the other
        // Web API calls in this adapter accept JSON.
        let form: String = form_urlencoded::Serializer::new(String::new())
            .append_pair("filename", name)
            .append_pair("length", &data.len().to_string())
            .finish();
        let response = self
            .execute(
                self.authenticated("files.getUploadURLExternal")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(form),
            )
            .await?;
        let reservation = api_result(response).await?;
        let id = response_field(&reservation, "file_id")?;
        let url = file_url(response_field(&reservation, "upload_url")?, "/upload/")?;

        // The serialized upload URL itself authorizes transfer. It never gets a bot token.
        self.execute(
            self.client
                .post(url)
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(data.to_vec()),
        )
        .await?;
        let mut complete = json!({"files": [{"id": id, "title": name}], "channel_id": to.channel});
        set_thread(&mut complete, to, options);
        if let Some(caption) = caption.filter(|text| !text.is_empty()) {
            complete["initial_comment"] = json!(caption);
        }
        self.api("files.completeUploadExternal", &complete).await?;
        Ok(Delivered::Done)
    }
}

/// Classify transport status before reading a response body. Slack's
/// Retry-After is in whole seconds and may be absent.
fn check_status(response: Response) -> Result<Response, Error> {
    let status = response.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        let retry_after = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse().ok())
            .map(Duration::from_secs);
        return Err(Error::RateLimited { retry_after });
    }
    if !status.is_success() {
        return Err(Error::Rejected {
            code: status.as_u16(),
        });
    }
    Ok(response)
}

/// Slack also returns application errors with HTTP 200. Keep arbitrary
/// provider error strings out of shared errors and logs.
async fn api_result(response: Response) -> Result<Value, Error> {
    let status = response.status().as_u16();
    let payload: Value = response.json().await.map_err(|_| Error::InvalidResponse)?;
    match payload["ok"].as_bool() {
        Some(true) => Ok(payload),
        Some(false)
            if matches!(
                payload["error"].as_str(),
                Some("ratelimited" | "rate_limited")
            ) =>
        {
            Err(Error::RateLimited { retry_after: None })
        }
        Some(false) => Err(Error::Rejected { code: status }),
        None => Err(Error::InvalidResponse),
    }
}

/// Resolve only a hosted Slack URL of the expected kind. Reject userinfo and
/// non-default ports before any workspace bytes or credentials can be sent.
fn file_url(raw: &str, prefix: &str) -> Result<Url, Error> {
    let url = Url::parse(raw).map_err(|_| Error::InvalidResponse)?;
    if url.scheme() != "https"
        || url.host_str() != Some("files.slack.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !url.path().starts_with(prefix)
    {
        return Err(Error::InvalidResponse);
    }
    Ok(url)
}

fn response_field<'a>(payload: &'a Value, field: &str) -> Result<&'a str, Error> {
    payload[field]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or(Error::InvalidResponse)
}

/// A destination carries Slack's opaque channel ID, including DM IDs.
fn validate_channel(destination: &Destination) -> Result<(), Error> {
    let channel = &destination.channel;
    if channel.len() < 2
        || !channel.starts_with(['C', 'D', 'G'])
        || !channel.bytes().all(|byte| byte.is_ascii_alphanumeric())
    {
        return Err(Error::Invalid("Slack channel"));
    }
    Ok(())
}

/// Slack routes replies to the root, never to an individual child reply.
fn set_thread(fields: &mut Value, to: &Destination, options: SendOptions<'_>) {
    if let Some(thread) = to
        .thread
        .as_deref()
        .or(options.reply_to)
        .filter(|id| !id.is_empty())
    {
        fields["thread_ts"] = json!(thread);
    }
}

/// Text and blocks use the same accessible, entity-escaped fallback.
fn message_body(channel: &Destination, content: &Content) -> Result<Value, Error> {
    validate_channel(channel)?;
    let (text, blocks) = match content {
        Content::Text(text) => (render_mrkdwn(text), None),
        Content::Card(card) => (render_mrkdwn(&card.fallback()), Some(render_card(card)?)),
    };
    if text.trim().is_empty() || text.chars().take(MAX_TEXT + 1).count() > MAX_TEXT {
        return Err(Error::Invalid("Slack message text length"));
    }
    let mut fields = json!({"channel": channel.channel, "text": text});
    if let Some(blocks) = blocks {
        fields["blocks"] = json!(blocks);
    }
    Ok(fields)
}

/// Trust the top-level Slack timestamp, including for chat.update.
fn delivered(to: &Destination, payload: &Value) -> Result<Delivered, Error> {
    let id = response_field(payload, "ts")?;
    Ok(Delivered::Message(MessageRef {
        destination: to.clone(),
        id: id.into(),
    }))
}

#[async_trait]
impl Adapter for Slack {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            send: true,
            threads: Threads::Replies,
            edit: true,
            delete: true,
            typing: false,
            buttons: true,
            dialect: Dialect::SlackMrkdwn,
            max_text: Some(MAX_TEXT),
            max_caption: None,
            upload_files: true,
            download_files: true,
            files: FileLimits {
                upload: None,
                download: None,
            },
            streaming: Streaming::None,
        }
    }

    async fn verify_and_parse(&self, request: Webhook<'_>) -> Result<Inbound, Error> {
        inbound::receive(&self.config, request)
    }

    fn render(&self, text: &RichText) -> String {
        render_mrkdwn(text)
    }

    async fn deliver(&self, operation: Outbound<'_>) -> Result<Delivered, Error> {
        match operation {
            Outbound::Send {
                to,
                content,
                options,
            } => {
                let mut fields = message_body(to, content)?;
                set_thread(&mut fields, to, options);
                if !options.show_link_preview {
                    fields["unfurl_links"] = json!(false);
                    fields["unfurl_media"] = json!(false);
                }
                let response = self.api("chat.postMessage", &fields).await?;
                // Persist the root actually used, including reply_to on a top-level destination.
                let mut sent_to = to.clone();
                sent_to.thread = fields["thread_ts"].as_str().map(str::to_owned);
                delivered(&sent_to, &response)
            }
            Outbound::Edit { message, content } => {
                let mut fields = message_body(&message.destination, content)?;
                if message.id.is_empty() {
                    return Err(Error::Invalid("Slack message ID"));
                }
                fields["ts"] = json!(message.id);
                let response = self.api("chat.update", &fields).await?;
                delivered(&message.destination, &response)
            }
            Outbound::Delete { message } => {
                validate_channel(&message.destination)?;
                if message.id.is_empty() {
                    return Err(Error::Invalid("Slack message ID"));
                }
                self.api(
                    "chat.delete",
                    &json!({"channel": message.destination.channel, "ts": message.id}),
                )
                .await?;
                Ok(Delivered::Done)
            }
            Outbound::Upload {
                to,
                file,
                caption,
                options,
            } => self.upload(to, file, caption, options).await,
            Outbound::Acknowledge { text: None, .. } => Ok(Delivered::Done),
            Outbound::Acknowledge { .. } => Err(Error::Unsupported(
                "Slack asynchronous interaction response",
            )),
            Outbound::Typing { .. } => Err(Error::Unsupported("Slack typing")),
            Outbound::Stream { .. } => Err(Error::Unsupported("Slack stream")),
        }
    }

    /// Resolve a current Slack-hosted link using files.info and cap reads
    /// during transfer. Remote file locations never get the bot token.
    async fn download(&self, reference: &FileRef, max_bytes: u64) -> Result<Vec<u8>, Error> {
        if reference.file_id.is_empty() || reference.size.is_some_and(|size| size > max_bytes) {
            return Err(Error::Invalid("Slack file reference or size"));
        }
        let mut info =
            Url::parse(&format!("{API}files.info")).map_err(|_| Error::InvalidResponse)?;
        info.query_pairs_mut()
            .append_pair("file", &reference.file_id);
        let response = self
            .execute(self.client.get(info).bearer_auth(&self.config.bot_token))
            .await?;
        let metadata = api_result(response).await?;
        let file = &metadata["file"];
        if file["is_external"].as_bool() == Some(true)
            || file["mode"].as_str() == Some("external")
            || file["filetype"].as_str() == Some("remote")
        {
            return Err(Error::Unsupported("Slack remote file"));
        }
        if file["size"].as_u64().is_some_and(|size| size > max_bytes) {
            return Err(Error::Invalid("Slack file size"));
        }
        let raw = response_field(file, "url_private_download")
            .or_else(|_| response_field(file, "url_private"))?;
        let url = file_url(raw, "/files-pri/")?;
        let mut response = self
            .execute(self.client.get(url).bearer_auth(&self.config.bot_token))
            .await?;
        if response
            .content_length()
            .is_some_and(|size| size > max_bytes)
        {
            return Err(Error::Invalid("Slack file size"));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
            if (bytes.len() as u64).saturating_add(chunk.len() as u64) > max_bytes {
                return Err(Error::Invalid("Slack file size"));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}
