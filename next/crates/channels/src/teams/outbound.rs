//! Connector operations on a trusted service URL. The app supplies the
//! verified connector route and owns scheduling and authorization.

use std::sync::Arc;

use async_trait::async_trait;
use http::Method;
use serde_json::{Value, json};
use url::Url;

use crate::{
    Adapter, Capabilities, Delivered, Dialect, Error, FileLimits, Inbound, MessageRef, Outbound,
    RichText, Streaming, Threads, Webhook, connector_http,
};

use super::{
    KeySource, TokenSource,
    auth::TokenCache,
    render::{MESSAGE_BYTES, activity, render_markdown},
};

/// Teams identity and one connector route. Use the complete service URL,
/// including its regional path and tenant segment when the provider supplies one.
pub struct Config {
    pub app_id: String,
    pub bot_id: Option<String>,
    pub service_url: String,
}

/// Feature-gated Bot Framework adapter with independent key and OAuth sources.
pub struct Teams {
    pub(super) app_id: String,
    pub(super) bot_id: Option<String>,
    pub(super) connector: Url,
    pub(super) keys: Arc<dyn KeySource>,
    tokens: Arc<dyn TokenSource>,
    token_cache: TokenCache,
    client: reqwest::Client,
}

impl Teams {
    /// Build an adapter for a configured Teams connector route. No credentials
    /// are fetched until an outbound operation is issued.
    pub fn new(
        config: Config,
        keys: Arc<dyn KeySource>,
        tokens: Arc<dyn TokenSource>,
    ) -> Result<Self, Error> {
        if config.app_id.is_empty() {
            return Err(Error::Invalid("Teams app id"));
        }
        Ok(Self {
            app_id: config.app_id,
            bot_id: config.bot_id,
            connector: service_url(&config.service_url)?,
            keys,
            tokens,
            token_cache: TokenCache::default(),
            client: connector_http::client()?,
        })
    }

    /// Convert one shared operation to a Connector method, URL and activity.
    fn request(&self, operation: &Outbound<'_>) -> Result<(Method, Url, Option<Value>), Error> {
        let mut url = self.connector.clone();
        let (to, method, tail, body) = match operation {
            Outbound::Send {
                to,
                content,
                options,
            } => {
                let mut activity = activity(content);
                let mut tail = vec!["activities"];
                if let Some(thread) = to.thread.as_deref() {
                    tail = vec!["replyChains", thread];
                } else if let Some(reply) = options.reply_to {
                    tail.push(reply);
                    activity["replyToId"] = json!(reply);
                }
                (*to, Method::POST, tail, Some(activity))
            }
            Outbound::Edit { message, content } => {
                let mut activity = activity(content);
                activity["id"] = json!(message.id);
                (
                    &message.destination,
                    Method::PUT,
                    vec!["activities", &message.id],
                    Some(activity),
                )
            }
            Outbound::Delete { message } => (
                &message.destination,
                Method::DELETE,
                vec!["activities", &message.id],
                None,
            ),
            Outbound::Typing { to } => {
                let mut activity = json!({"type": "typing"});
                if let Some(thread) = &to.thread {
                    activity["replyToId"] = json!(thread);
                }
                (*to, Method::POST, vec!["activities"], Some(activity))
            }
            _ => return Err(Error::Unsupported("Teams operation")),
        };
        // Add IDs as path segments. An opaque provider ID cannot change the
        // origin, query or endpoint, even if it includes URL metacharacters.
        if std::iter::once(to.channel.as_str())
            .chain(tail.iter().copied())
            .any(|segment| matches!(segment, "" | "." | ".."))
        {
            return Err(Error::Invalid("Teams destination"));
        }
        url.path_segments_mut()
            .map_err(|_| Error::Invalid("Teams service URL"))?
            .pop_if_empty()
            .extend(["v3", "conversations", &to.channel])
            .extend(tail);
        if body
            .as_ref()
            .is_some_and(|body| body.to_string().len() > MESSAGE_BYTES)
        {
            return Err(Error::Invalid("Teams message size"));
        }
        Ok((method, url, body))
    }
}

/// Parse the trusted connector base with no embedded credentials or other URL
/// components that could silently affect authorization or request routing.
pub(super) fn service_url(value: &str) -> Result<Url, Error> {
    let mut url = Url::parse(value).map_err(|_| Error::Invalid("Teams service URL"))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Invalid("Teams service URL"));
    }
    // A trailing slash is immaterial for constructing the outbound route.
    url.path_segments_mut()
        .map_err(|_| Error::Invalid("Teams service URL"))?
        .pop_if_empty();
    Ok(url)
}

#[async_trait]
impl Adapter for Teams {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            send: true,
            threads: Threads::Replies,
            edit: true,
            delete: true,
            typing: true,
            buttons: true,
            dialect: Dialect::TeamsMarkdown,
            // The provider caps bytes of the entire activity, not visible text.
            max_text: None,
            max_caption: None,
            upload_files: false,
            download_files: false,
            files: FileLimits {
                upload: None,
                download: None,
            },
            streaming: Streaming::None,
        }
    }

    async fn verify_and_parse(&self, request: Webhook<'_>) -> Result<Inbound, Error> {
        self.inbound(request).await
    }

    fn render(&self, text: &RichText) -> String {
        render_markdown(text)
    }

    async fn deliver(&self, operation: Outbound<'_>) -> Result<Delivered, Error> {
        let (method, url, body) = self.request(&operation)?;
        let token = self.token_cache.get(self.tokens.as_ref()).await?;
        let mut request = self.client.request(method, url).bearer_auth(token);
        if let Some(body) = &body {
            request = request.json(body);
        }
        let response = connector_http::send(request).await?;
        match operation {
            Outbound::Send { to, .. } => {
                let value: Value = response.json().await.map_err(|_| Error::InvalidResponse)?;
                let id = connector_http::string(&value, "/id").ok_or(Error::InvalidResponse)?;
                Ok(Delivered::Message(MessageRef {
                    destination: to.clone(),
                    id,
                }))
            }
            Outbound::Edit { message, .. } => Ok(Delivered::Message(message.clone())),
            _ => Ok(Delivered::Done),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ClientCredentials, OpenIdKeys};
    use super::*;
    use crate::{Content, ConversationKind, Destination, SendOptions};

    #[test]
    fn connector_operations_keep_the_region_and_select_the_correct_resource() {
        let adapter = Teams::new(
            Config {
                app_id: "fixture".into(),
                bot_id: None,
                service_url: "https://example.com/region/".into(),
            },
            Arc::new(OpenIdKeys::new().unwrap()),
            Arc::new(
                ClientCredentials::new("botframework.com", "fixture".into(), "fixture".into())
                    .unwrap(),
            ),
        )
        .unwrap();
        let conversation = Destination {
            channel: "19:abc@thread.tacv2".into(),
            thread: None,
            kind: ConversationKind::Broadcast,
        };
        let thread = Destination {
            thread: Some("123".into()),
            ..conversation.clone()
        };
        let content = Content::Text(RichText::text("Hello"));
        let target = MessageRef {
            destination: thread.clone(),
            id: "456".into(),
        };
        let base = "/region/v3/conversations/19:abc@thread.tacv2";
        for (operation, method, suffix, body) in [
            (
                Outbound::Send {
                    to: &conversation,
                    content: &content,
                    options: SendOptions::default(),
                },
                Method::POST,
                "/activities",
                Some(json!({"type":"message","textFormat":"markdown","text":"Hello"})),
            ),
            (
                Outbound::Send {
                    to: &conversation,
                    content: &content,
                    options: SendOptions {
                        reply_to: Some("123"),
                        ..SendOptions::default()
                    },
                },
                Method::POST,
                "/activities/123",
                Some(
                    json!({"type":"message","textFormat":"markdown","text":"Hello","replyToId":"123"}),
                ),
            ),
            (
                Outbound::Send {
                    to: &thread,
                    content: &content,
                    options: SendOptions::default(),
                },
                Method::POST,
                "/replyChains/123",
                Some(json!({"type":"message","textFormat":"markdown","text":"Hello"})),
            ),
            (
                Outbound::Typing { to: &thread },
                Method::POST,
                "/activities",
                Some(json!({"type":"typing","replyToId":"123"})),
            ),
            (
                Outbound::Edit {
                    message: &target,
                    content: &content,
                },
                Method::PUT,
                "/activities/456",
                Some(json!({"type":"message","textFormat":"markdown","text":"Hello","id":"456"})),
            ),
            (
                Outbound::Delete { message: &target },
                Method::DELETE,
                "/activities/456",
                None,
            ),
        ] {
            let (actual_method, url, actual_body) = adapter.request(&operation).unwrap();
            assert_eq!(actual_method, method);
            assert_eq!(url.path(), format!("{base}{suffix}"));
            assert_eq!(actual_body, body);
        }
    }
}
