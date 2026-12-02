//! Asynchronous Google Chat message delivery, scoped to Chat API resources
//! authenticated by an app-provided service-account token.

use std::sync::Arc;

use async_trait::async_trait;
use http::Method;
use serde_json::{Value, json};
use url::Url;

use crate::{
    Adapter, Capabilities, Delivered, Destination, Dialect, Error, FileLimits, Inbound, MessageRef,
    Outbound, RichText, Streaming, Threads, Webhook, connector_http,
};

use super::{
    Audience, CHAT_BOT_SCOPE, GoogleKeys, KeySource, TokenSource,
    render::{MARKUP_SYNTAX, check_size, literal, message, render_text},
};

const API: &str = "https://chat.googleapis.com/v1/";

/// Chat app identity and inbound authentication mode. The bot user ID is the
/// app's Chat resource name, such as `users/123`, used for membership events.
pub struct Config {
    pub audience: Audience,
    pub bot_user_id: String,
}

/// Feature-gated Chat interaction and REST adapter.
pub struct GoogleChat {
    pub(super) audience: Audience,
    pub(super) keys: Arc<dyn KeySource>,
    pub(super) bot_user_id: String,
    tokens: Arc<dyn TokenSource>,
    client: reqwest::Client,
    api: Url,
}

impl GoogleChat {
    /// Use the Google-published keys for the configured auth mode.
    pub fn new(config: Config, tokens: Arc<dyn TokenSource>) -> Result<Self, Error> {
        let keys = Arc::new(GoogleKeys::new(&config.audience)?);
        Self::with_keys(config, keys, tokens)
    }

    /// Inject an alternate trusted signing-key source for this auth mode.
    pub fn with_keys(
        config: Config,
        keys: Arc<dyn KeySource>,
        tokens: Arc<dyn TokenSource>,
    ) -> Result<Self, Error> {
        config.audience.validate()?;
        if config
            .bot_user_id
            .strip_prefix("users/")
            .filter(|id| valid_id(id))
            .is_none()
        {
            return Err(Error::Invalid("Google Chat app user id"));
        }
        Ok(Self {
            audience: config.audience,
            keys,
            bot_user_id: config.bot_user_id,
            tokens,
            client: connector_http::client()?,
            api: Url::parse(API).map_err(|_| Error::Invalid("Google Chat API URL"))?,
        })
    }

    /// Map an authorized operation to the Chat API without following any URL
    /// supplied by the webhook or interpreting message names across spaces.
    fn request(&self, operation: &Outbound<'_>) -> Result<(Method, Url, Option<Value>), Error> {
        let mut url = self.api.clone();
        let (to, id, method, body) = match operation {
            Outbound::Send { to, content, .. } => {
                let mut body = message(content);
                if let Some((address, reply_option)) = thread(to)? {
                    body["thread"] = address;
                    url.query_pairs_mut()
                        .append_pair("messageReplyOption", reply_option);
                }
                (*to, None, Method::POST, Some(body))
            }
            Outbound::Edit {
                message: target,
                content,
            } => {
                let mut body = message(content);
                // The patch API cannot update fallbackText. Use visible text
                // for the replacement's fallback and clear old cards on text edits.
                if let Some(fallback) = body
                    .as_object_mut()
                    .and_then(|object| object.remove("fallbackText"))
                {
                    body["text"] = json!(literal(fallback.as_str().unwrap_or_default()));
                    body["markupSyntax"] = json!(MARKUP_SYNTAX);
                } else {
                    body["cardsV2"] = json!([]);
                }
                url.query_pairs_mut()
                    .append_pair("updateMask", "text,cardsV2");
                (
                    &target.destination,
                    Some(target.id.as_str()),
                    Method::PATCH,
                    Some(body),
                )
            }
            Outbound::Delete { message } => (
                &message.destination,
                Some(message.id.as_str()),
                Method::DELETE,
                None,
            ),
            _ => return Err(Error::Unsupported("Google Chat operation")),
        };
        let space = space_id(to)?;
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| Error::Invalid("Google Chat API URL"))?;
        segments
            .pop_if_empty()
            .extend(["spaces", space, "messages"]);
        if let Some(name) = id {
            segments.push(child_id(name, space, "messages")?);
        }
        drop(segments);
        if let Some(body) = &body {
            check_size(body)?;
        }
        Ok((method, url, body))
    }
}

/// Convert the connection-scoped thread address to a Chat API thread object.
/// A new application-owned key may create a thread. A provider ID must exist.
pub(super) fn thread(to: &Destination) -> Result<Option<(Value, &'static str)>, Error> {
    let Some(thread) = to.thread.as_deref() else {
        return Ok(None);
    };
    if let Some(key) = thread.strip_prefix("key:") {
        if key.is_empty() || key.chars().count() > 4000 {
            return Err(Error::Invalid("Google Chat thread key"));
        }
        return Ok(Some((
            json!({"threadKey": key}),
            "REPLY_MESSAGE_FALLBACK_TO_NEW_THREAD",
        )));
    }
    child_id(thread, space_id(to)?, "threads")?;
    Ok(Some((json!({"name": thread}), "REPLY_MESSAGE_OR_FAIL")))
}

/// Validate the shape and ownership of a resource under the supplied space.
fn child_id<'a>(name: &'a str, space: &str, kind: &str) -> Result<&'a str, Error> {
    let id = name
        .strip_prefix("spaces/")
        .and_then(|name| name.strip_prefix(space))
        .and_then(|name| name.strip_prefix('/'))
        .and_then(|name| name.strip_prefix(kind))
        .and_then(|name| name.strip_prefix('/'))
        .filter(|id| valid_id(id));
    id.ok_or(Error::Invalid("Google Chat resource name"))
}

fn space_id(to: &Destination) -> Result<&str, Error> {
    to.channel
        .strip_prefix("spaces/")
        .filter(|id| valid_id(id))
        .ok_or(Error::Invalid("Google Chat space name"))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !matches!(id, "." | "..")
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

#[async_trait]
impl Adapter for GoogleChat {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            send: true,
            threads: Threads::Replies,
            edit: true,
            delete: true,
            typing: false,
            buttons: true,
            dialect: Dialect::GoogleChat,
            // Chat's byte limit covers all contents of the message.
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
        render_text(text)
    }

    async fn deliver(&self, operation: Outbound<'_>) -> Result<Delivered, Error> {
        let (method, url, body) = self.request(&operation)?;
        let token = self.tokens.access_token(CHAT_BOT_SCOPE).await?;
        if token.is_empty() {
            return Err(Error::InvalidResponse);
        }
        let mut request = self.client.request(method, url).bearer_auth(token);
        if let Some(body) = &body {
            request = request.json(body);
        }
        let response = connector_http::send(request).await?;
        match operation {
            Outbound::Send { to, .. } => {
                let value: Value = response.json().await.map_err(|_| Error::InvalidResponse)?;
                let id = connector_http::string(&value, "/name").ok_or(Error::InvalidResponse)?;
                let space = space_id(to)?;
                child_id(&id, space, "messages").map_err(|_| Error::InvalidResponse)?;
                let mut destination = to.clone();
                if let Some(thread) = connector_http::string(&value, "/thread/name") {
                    child_id(&thread, space, "threads").map_err(|_| Error::InvalidResponse)?;
                    destination.thread = Some(thread);
                }
                Ok(Delivered::Message(MessageRef { destination, id }))
            }
            Outbound::Edit { message, .. } => Ok(Delivered::Message(message.clone())),
            _ => Ok(Delivered::Done),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Content, ConversationKind, SendOptions};

    struct NoToken;

    #[async_trait]
    impl TokenSource for NoToken {
        async fn access_token(&self, _: &str) -> Result<String, Error> {
            panic!("request construction must remain pure")
        }
    }

    #[test]
    fn messages_thread_by_name_or_key_and_mutations_stay_within_the_space() {
        let chat = GoogleChat::new(
            Config {
                audience: Audience::ProjectNumber("123".into()),
                bot_user_id: "users/123".into(),
            },
            Arc::new(NoToken),
        )
        .unwrap();
        let space = Destination {
            channel: "spaces/AAA".into(),
            thread: None,
            kind: ConversationKind::Group,
        };
        let named = Destination {
            thread: Some("spaces/AAA/threads/BBB".into()),
            ..space.clone()
        };
        let keyed = Destination {
            thread: Some("key:build-42".into()),
            ..space.clone()
        };
        let content = Content::Text(RichText::text("Hi"));
        for (to, thread, query) in [
            (&space, None, None),
            (
                &named,
                Some(json!({"name":"spaces/AAA/threads/BBB"})),
                Some("messageReplyOption=REPLY_MESSAGE_OR_FAIL"),
            ),
            (
                &keyed,
                Some(json!({"threadKey":"build-42"})),
                Some("messageReplyOption=REPLY_MESSAGE_FALLBACK_TO_NEW_THREAD"),
            ),
        ] {
            let (method, url, body) = chat
                .request(&Outbound::Send {
                    to,
                    content: &content,
                    options: SendOptions::default(),
                })
                .unwrap();
            assert_eq!(method, Method::POST);
            assert_eq!(url.path(), "/v1/spaces/AAA/messages");
            assert_eq!(url.query(), query);
            let mut expected = json!({"text":"Hi","markupSyntax":"MARKUP_SYNTAX_CHAT"});
            if let Some(thread) = thread {
                expected["thread"] = thread;
            }
            assert_eq!(body, Some(expected));
        }

        let target = MessageRef {
            destination: named,
            id: "spaces/AAA/messages/XYZ.FOO".into(),
        };
        let (method, url, body) = chat
            .request(&Outbound::Edit {
                message: &target,
                content: &content,
            })
            .unwrap();
        assert_eq!(method, Method::PATCH);
        assert_eq!(
            url.as_str(),
            "https://chat.googleapis.com/v1/spaces/AAA/messages/XYZ.FOO?updateMask=text%2CcardsV2"
        );
        assert_eq!(
            body,
            Some(json!({"text":"Hi","cardsV2":[],"markupSyntax":"MARKUP_SYNTAX_CHAT"}))
        );
        let (method, url, body) = chat
            .request(&Outbound::Delete { message: &target })
            .unwrap();
        assert_eq!(method, Method::DELETE);
        assert_eq!(url.path(), "/v1/spaces/AAA/messages/XYZ.FOO");
        assert!(body.is_none());

        // The documented limit counts characters, including multibyte keys.
        let mut unicode = keyed;
        unicode.thread = Some(format!("key:{}", "é".repeat(4000)));
        assert!(thread(&unicode).unwrap().is_some());
        unicode.thread.as_mut().unwrap().push('é');
        assert_eq!(
            thread(&unicode),
            Err(Error::Invalid("Google Chat thread key"))
        );

        let foreign = MessageRef {
            id: "spaces/ZZZ/messages/XYZ.FOO".into(),
            ..target
        };
        assert_eq!(
            chat.request(&Outbound::Delete { message: &foreign }),
            Err(Error::Invalid("Google Chat resource name"))
        );
    }
}
