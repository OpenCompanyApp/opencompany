//! Webhook entrypoint. Two request shapes share one endpoint:
//!
//! * **Interactions**, signed by Discord with Ed25519 and acknowledged within
//!   three seconds. Slash commands, buttons and modal submits are deferred so
//!   the app can answer later through the follow-up webhook.
//! * **Gateway events**, posted back to this endpoint by the app's own
//!   WebSocket bridge with a shared secret. Regular messages and reactions
//!   only arrive this way.
//!
//! Parsing happens strictly after authentication. The returned response is the
//! protocol acknowledgement; persisting the events before replying is the
//! caller's job.

use ed25519_dalek::VerifyingKey;
use http::{HeaderValue, Method, Response, StatusCode};
use serde_json::{Value, json};

use crate::{
    Actor, ConversationKind, Destination, Error, Event, EventKind, FileRef, Inbound, Message,
    Webhook,
};

use super::crypto;

/// Header marking a request as forwarded by the app's gateway bridge.
pub const GATEWAY_SOURCE_HEADER: &str = "x-gateway-source";

/// Header carrying the bridge's shared secret.
pub const GATEWAY_SECRET_HEADER: &str = "x-gateway-secret";

/// Required value of [`GATEWAY_SOURCE_HEADER`], matching Chatogrator's bridge.
pub const GATEWAY_SOURCE: &str = "discord-gateway";

// Interaction types Discord can POST.
const PING: u64 = 1;
const APPLICATION_COMMAND: u64 = 2;
const MESSAGE_COMPONENT: u64 = 3;
const APPLICATION_COMMAND_AUTOCOMPLETE: u64 = 4;
const MODAL_SUBMIT: u64 = 5;

// Command option types that nest further options instead of carrying a value.
const SUB_COMMAND: u64 = 1;
const SUB_COMMAND_GROUP: u64 = 2;

// Channel types that mark an announcement surface or a thread.
const GUILD_ANNOUNCEMENT: u64 = 5;
const ANNOUNCEMENT_THREAD: u64 = 10;

/// Trust anchors of the selected connection, resolved once by the adapter.
pub(super) struct Trust<'a> {
    pub key: &'a VerifyingKey,
    /// `None` disables forwarded gateway events for this connection.
    pub gateway_secret: Option<&'a str>,
}

/// Authenticate and normalize one webhook delivery.
pub(super) fn receive(request: Webhook<'_>, trust: Trust<'_>) -> Result<Inbound, Error> {
    if request.method != Method::POST {
        return Err(Error::Invalid("expected POST"));
    }
    let bridged = sole_header(request.headers, GATEWAY_SOURCE_HEADER)
        .is_some_and(|value| value.as_bytes() == GATEWAY_SOURCE.as_bytes());
    if bridged {
        gateway(request, trust)
    } else {
        interaction(request, trust)
    }
}

/// Verify the Ed25519 signature over `timestamp || body`, bound its age, then
/// build the deferred acknowledgement for the interaction type.
fn interaction(request: Webhook<'_>, trust: Trust<'_>) -> Result<Inbound, Error> {
    let signature =
        sole_header(request.headers, crypto::SIGNATURE_HEADER).ok_or(Error::Unauthorized)?;
    let timestamp =
        sole_header(request.headers, crypto::TIMESTAMP_HEADER).ok_or(Error::Unauthorized)?;
    let signature = signature.to_str().map_err(|_| Error::Unauthorized)?;
    let timestamp = timestamp.to_str().map_err(|_| Error::Unauthorized)?;
    // Order matters: prove authenticity on the raw bytes, then reject replays,
    // and only then spend work parsing request-supplied JSON.
    crypto::verify(trust.key, signature, timestamp, request.body)?;
    if !crypto::fresh(timestamp, request.received_at) {
        return Err(Error::Unauthorized);
    }
    let interaction: Value = serde_json::from_slice(request.body)
        .map_err(|_| Error::Invalid("Discord interaction JSON"))?;
    if !interaction.is_object() {
        return Err(Error::Invalid("Discord interaction object"));
    }
    let mut events = Vec::new();
    let ack = match interaction["type"].as_u64() {
        Some(PING) => json!({ "type": 1 }),
        Some(APPLICATION_COMMAND) => {
            events.push(command(&interaction)?);
            json!({ "type": 5 })
        }
        Some(MESSAGE_COMPONENT) => {
            events.push(component(&interaction)?);
            json!({ "type": 6 })
        }
        Some(APPLICATION_COMMAND_AUTOCOMPLETE) => json!({ "type": 8, "data": { "choices": [] } }),
        Some(MODAL_SUBMIT) => {
            events.push(modal(&interaction)?);
            // A modal opened by a command has no message to update.
            let deferred = if interaction["message"].is_object() {
                6
            } else {
                5
            };
            json!({ "type": deferred })
        }
        _ => return Err(Error::Invalid("Discord interaction type")),
    };
    Ok(Inbound {
        events,
        response: json_response(StatusCode::OK, ack),
    })
}

/// Check the bridge's shared secret, then normalize the forwarded dispatch.
fn gateway(request: Webhook<'_>, trust: Trust<'_>) -> Result<Inbound, Error> {
    let presented =
        sole_header(request.headers, GATEWAY_SECRET_HEADER).ok_or(Error::Unauthorized)?;
    if !trust
        .gateway_secret
        .is_some_and(|secret| crypto::secret_matches(secret, presented.as_bytes()))
    {
        return Err(Error::Unauthorized);
    }
    let envelope: Value = serde_json::from_slice(request.body)
        .map_err(|_| Error::Invalid("Discord gateway envelope"))?;
    if envelope["type"] != "gateway_event" {
        return Err(Error::Invalid("Discord gateway envelope type"));
    }
    let event = envelope["event"]
        .as_str()
        .ok_or(Error::Invalid("Discord gateway event"))?;
    let empty = json!({});
    let data = match envelope.get("data") {
        None => &empty,
        Some(data) if data.is_object() => data,
        Some(_) => return Err(Error::Invalid("Discord gateway event data")),
    };
    let provider_kind = event.to_ascii_lowercase();
    // Keys are derived from the event content because a gateway dispatch has no
    // delivery id: after a RESUME, Discord replays dispatches the app has seen.
    let (key, actor, kind) = match event {
        "MESSAGE_CREATE" => {
            let message = message(data)?;
            let key = format!("message_create:{}", message.id);
            let kind = if message.files.is_empty() {
                EventKind::Message { message }
            } else {
                EventKind::File { message }
            };
            (key, message_actor(data), kind)
        }
        "MESSAGE_UPDATE" => {
            let message = message(data)?;
            let key = format!(
                "message_update:{}:{}",
                message.id,
                string(&data["edited_timestamp"]).unwrap_or_default()
            );
            (key, message_actor(data), EventKind::Edit { message })
        }
        "MESSAGE_DELETE" => {
            let id = required_id(&data["id"])?;
            (
                format!("message_delete:{id}"),
                None,
                EventKind::Delete {
                    message_ids: vec![id],
                },
            )
        }
        "MESSAGE_REACTION_ADD" | "MESSAGE_REACTION_REMOVE" => {
            let user_id = required_id(&data["user_id"])?;
            let message_id = required_id(&data["message_id"])?;
            let emoji =
                reaction_id(&data["emoji"]).ok_or(Error::Invalid("Discord reaction emoji"))?;
            let added = event == "MESSAGE_REACTION_ADD";
            // One user reacts with one emoji on many messages.
            let key = format!("{provider_kind}:{message_id}:{user_id}:{emoji}");
            let reaction = EventKind::Reaction {
                message_id,
                added: if added {
                    vec![emoji.clone()]
                } else {
                    Vec::new()
                },
                removed: if added { Vec::new() } else { vec![emoji] },
                counts: Vec::new(),
            };
            let actor = user_actor(&data["member"]["user"]).or_else(|| {
                Some(Actor {
                    id: user_id.clone(),
                    username: None,
                    is_bot: false,
                    is_chat: false,
                })
            });
            (key, actor, reaction)
        }
        // The bridge forwards only what it is configured for. Anything else is
        // acknowledged without events rather than guessed at.
        _ => {
            return Ok(Inbound {
                events: Vec::new(),
                response: no_content(),
            });
        }
    };
    Ok(Inbound {
        events: vec![Event {
            idempotency_key: key,
            actor,
            destination: message_destination(data),
            provider_kind,
            kind,
            payload: data.clone(),
        }],
        response: no_content(),
    })
}

/// Slash commands become the typed command line `/name argument…`. Subcommand
/// names are part of the line, as the user typed them.
fn command(interaction: &Value) -> Result<Event, Error> {
    let data = &interaction["data"];
    let name = data["name"].as_str().unwrap_or_default();
    let argument = command_line(&data["options"]);
    let mut text = format!("/{name}");
    if !argument.is_empty() {
        text.push(' ');
        text.push_str(&argument);
    }
    let id = required_id(&interaction["id"])?;
    Ok(Event {
        idempotency_key: format!("interaction:{id}"),
        actor: interaction_actor(interaction),
        destination: interaction_destination(interaction),
        provider_kind: "application_command".into(),
        kind: EventKind::Command {
            name: name.to_owned(),
            addressed_to: None,
            argument,
            message: Message {
                id,
                text,
                reply_to: None,
                media_group: None,
                // Attachments a user added to the command arrive pre-resolved.
                files: attachments(&data["resolved"]["attachments"]),
            },
        },
        payload: interaction.clone(),
    })
}

/// Flatten command options in declaration order: names of subcommands and
/// groups, then scalar values rendered as PHP renders them.
fn command_line(options: &Value) -> String {
    let mut parts = Vec::new();
    flatten(options, &mut parts);
    parts.join(" ")
}

fn flatten(options: &Value, parts: &mut Vec<String>) {
    for option in items(options) {
        match option["type"].as_u64() {
            Some(SUB_COMMAND | SUB_COMMAND_GROUP) => {
                if let Some(name) = option["name"].as_str() {
                    parts.push(name.to_owned());
                }
                flatten(&option["options"], parts);
            }
            _ => {
                if let Some(value) = scalar(&option["value"]) {
                    parts.push(value);
                }
            }
        }
    }
}

/// Render an option value the way PHP's string concatenation does. Structured
/// values are skipped instead of becoming the literal text "Array".
fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(if let Some(integer) = number.as_i64() {
            integer.to_string()
        } else {
            number.as_f64()?.to_string()
        }),
        Value::Bool(value) => Some(u8::from(*value).to_string()),
        _ => None,
    }
}

/// Component interactions (buttons and select menus) become button events. The
/// selected values stay in the payload because the neutral button has no
/// multi-value form.
fn component(interaction: &Value) -> Result<Event, Error> {
    let id = required_id(&interaction["id"])?;
    Ok(Event {
        idempotency_key: format!("interaction:{id}"),
        actor: interaction_actor(interaction),
        destination: interaction_destination(interaction),
        provider_kind: "message_component".into(),
        kind: EventKind::Button {
            // Follow-ups are authorized by the interaction token. The numeric
            // interaction id cannot address a response, so the token is the
            // handle the caller passes back to acknowledge or edit.
            interaction_id: interaction_token(interaction)?.to_owned(),
            action: string(&interaction["data"]["custom_id"]),
            message_id: id_string(&interaction["message"]["id"]),
            inline_message_id: None,
        },
        payload: interaction.clone(),
    })
}

/// Modal submissions have no neutral event. They survive as provider events
/// with the submitted fields in the payload.
fn modal(interaction: &Value) -> Result<Event, Error> {
    let id = required_id(&interaction["id"])?;
    interaction_token(interaction)?;
    Ok(Event {
        idempotency_key: format!("interaction:{id}"),
        actor: interaction_actor(interaction),
        destination: interaction_destination(interaction),
        provider_kind: "modal_submit".into(),
        kind: EventKind::Provider,
        payload: interaction.clone(),
    })
}

fn interaction_token(interaction: &Value) -> Result<&str, Error> {
    interaction["token"]
        .as_str()
        .filter(|token| !token.is_empty())
        .ok_or(Error::Invalid("missing Discord interaction token"))
}

/// Guild interactions carry the user under `member.user`; DMs carry it directly.
fn interaction_actor(interaction: &Value) -> Option<Actor> {
    user_actor(&interaction["member"]["user"]).or_else(|| user_actor(&interaction["user"]))
}

/// The channel an interaction belongs to. A thread is itself a channel, so its
/// id is the channel here; the partial `channel` object only reveals the kind.
fn interaction_destination(interaction: &Value) -> Option<Destination> {
    let channel = &interaction["channel"];
    let kind = conversation_kind(
        id_string(&interaction["guild_id"]).is_some(),
        matches!(
            channel["type"].as_u64(),
            Some(GUILD_ANNOUNCEMENT | ANNOUNCEMENT_THREAD)
        ),
    );
    Some(Destination {
        channel: id_string(&interaction["channel_id"]).or_else(|| id_string(&channel["id"]))?,
        thread: None,
        kind,
    })
}

/// A gateway message names only its channel. Inside a thread that id is the
/// thread's own channel id, which REST accepts wherever a channel is expected,
/// so no separate thread part is needed to route a reply.
fn message_destination(data: &Value) -> Option<Destination> {
    Some(Destination {
        channel: id_string(&data["channel_id"])?,
        thread: None,
        kind: conversation_kind(id_string(&data["guild_id"]).is_some(), false),
    })
}

/// DMs are direct. Guild surfaces are groups unless Discord marks them as
/// announcements; the gateway message payload does not carry the channel type.
fn conversation_kind(guild: bool, announcement: bool) -> ConversationKind {
    if !guild {
        ConversationKind::Direct
    } else if announcement {
        ConversationKind::Broadcast
    } else {
        ConversationKind::Group
    }
}

/// Authored message fields shared by creation, edit and slash-command events.
fn message(data: &Value) -> Result<Message, Error> {
    Ok(Message {
        id: required_id(&data["id"])?,
        text: plain_text(data["content"].as_str().unwrap_or_default()),
        reply_to: id_string(&data["message_reference"]["message_id"]),
        media_group: None,
        files: attachments(&data["attachments"]),
    })
}

/// A message author is a user, unless the message was posted by a webhook, in
/// which case the displayed identity is spoofable and never a human account.
fn message_actor(data: &Value) -> Option<Actor> {
    let mut actor = user_actor(&data["author"])?;
    actor.is_bot |= id_string(&data["webhook_id"]).is_some();
    Some(actor)
}

fn user_actor(user: &Value) -> Option<Actor> {
    Some(Actor {
        id: id_string(&user["id"])?,
        username: string(&user["username"]),
        is_bot: user["bot"].as_bool().unwrap_or(false) || user["system"].as_bool().unwrap_or(false),
        is_chat: false,
    })
}

/// Unicode emoji are their own name. Custom emoji need `name:id` to address
/// the reaction endpoint.
fn reaction_id(emoji: &Value) -> Option<String> {
    let name = emoji["name"].as_str()?;
    match emoji["id"].as_str() {
        Some(id) if !id.is_empty() => Some(format!("{name}:{id}")),
        _ => Some(name.to_owned()),
    }
}

/// Attachments have no file id to re-download by. The signed CDN URL is the
/// only handle, so it travels in `file_id` and is validated before use.
fn attachments(value: &Value) -> Vec<FileRef> {
    match value {
        Value::Array(items) => items.iter().filter_map(attachment).collect(),
        // Resolved attachments of a command are keyed by attachment id.
        Value::Object(map) => map.values().filter_map(attachment).collect(),
        _ => Vec::new(),
    }
}

fn attachment(value: &Value) -> Option<FileRef> {
    let mime_type = string(&value["content_type"]);
    Some(FileRef {
        kind: match mime_type.as_deref() {
            Some(mime) if mime.starts_with("image/") => "image",
            Some(mime) if mime.starts_with("video/") => "video",
            Some(mime) if mime.starts_with("audio/") => "audio",
            _ => "file",
        }
        .into(),
        file_id: string(&value["url"]).filter(|url| !url.is_empty())?,
        file_unique_id: None,
        file_name: string(&value["filename"]),
        mime_type,
        size: value["size"].as_u64(),
    })
}

fn id_string(value: &Value) -> Option<String> {
    value
        .as_u64()
        .map(|id| id.to_string())
        .or_else(|| string(value).filter(|id| !id.is_empty()))
}

fn required_id(value: &Value) -> Result<String, Error> {
    id_string(value).ok_or(Error::Invalid("missing Discord object id"))
}

fn string(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// The single value of a header, or `None` when it is absent or repeated. A
/// repeated security header is ambiguous and must never be matched.
fn sole_header<'a>(headers: &'a http::HeaderMap, name: &str) -> Option<&'a HeaderValue> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

/// The acknowledgement for a forwarded gateway event: nothing to send back.
fn no_content() -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = StatusCode::NO_CONTENT;
    response
}

fn json_response(status: StatusCode, body: Value) -> Response<Vec<u8>> {
    let mut response = Response::new(body.to_string().into_bytes());
    *response.status_mut() = status;
    response.headers_mut().insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// Port of Chatogrator's `toPlainText`: what the app, an agent or a search
/// index reads. Discord-only syntax is rewritten to readable text first, then
/// the formatting PHP strips is stripped here, in the same order, so stored
/// text stays comparable across the rewrite. Whatever PHP leaves alone is left
/// alone here too.
pub fn plain_text(content: &str) -> String {
    let text = discord_syntax(content);
    let text = pair(&text, "||", "||");
    let text = pair(&text, "**", "**");
    let text = pair(&text, "*", "*");
    let text = pair(&text, "~~", "~~");
    let text = links(&text);
    inline_code(&text)
}

/// Rewrite `<…>` constructs: mentions, channels, roles, custom emoji and
/// timestamps. Every construct starts with `<` and a distinct second
/// character, and no replacement contains `<`, so one left-to-right pass
/// equals PHP's sequence of `preg_replace` calls.
fn discord_syntax(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        rest = &rest[start + 1..];
        match angle(rest) {
            Some((consumed, replacement)) => {
                out.push_str(&replacement);
                rest = &rest[consumed..];
            }
            None => out.push('<'),
        }
    }
    out.push_str(rest);
    out
}

/// Match one `<…>` construct at the start of `tail`, the text after `<`.
/// Returns the bytes consumed and the replacement text.
fn angle(tail: &str) -> Option<(usize, String)> {
    for (prefix, rendered) in [("@!", "@"), ("@", "@"), ("#", "#"), ("@&", "@&")] {
        if let Some((consumed, word)) = delimited(tail, prefix, b'>', is_word) {
            return Some((consumed, format!("{rendered}{word}")));
        }
    }
    for prefix in ["a:", ":"] {
        if let Some((consumed, name)) = emoji(tail, prefix) {
            return Some((consumed, format!(":{name}:")));
        }
    }
    timestamp(tail).map(|consumed| (consumed, "(timestamp)".to_owned()))
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_digit(byte: u8) -> bool {
    byte.is_ascii_digit()
}

/// The longest non-empty run of bytes matching `predicate`.
fn take(text: &str, predicate: impl Fn(u8) -> bool) -> Option<(usize, &str)> {
    let len = text
        .bytes()
        .position(|byte| !predicate(byte))
        .unwrap_or(text.len());
    (len > 0).then(|| (len, &text[..len]))
}

/// `prefix`, a non-empty run, then the `end` byte, as in `<@(\w+)>`.
fn delimited<'a>(
    tail: &'a str,
    prefix: &str,
    end: u8,
    predicate: impl Fn(u8) -> bool,
) -> Option<(usize, &'a str)> {
    let rest = tail.strip_prefix(prefix)?;
    let (len, run) = take(rest, predicate)?;
    (rest.as_bytes().get(len) == Some(&end)).then(|| (prefix.len() + len + 1, run))
}

/// `<a:name:id>` or `<:name:id>`; returns the emoji name.
fn emoji<'a>(tail: &'a str, prefix: &str) -> Option<(usize, &'a str)> {
    let rest = tail.strip_prefix(prefix)?;
    let (name_len, name) = take(rest, is_word)?;
    let ids = rest[name_len..].strip_prefix(':')?;
    let (id_len, _) = take(ids, is_digit)?;
    (ids.as_bytes().get(id_len) == Some(&b'>'))
        .then(|| (prefix.len() + name_len + 1 + id_len + 1, name))
}

/// `<t:unix>` or `<t:unix:style>`.
fn timestamp(tail: &str) -> Option<usize> {
    let rest = tail.strip_prefix("t:")?;
    let (len, _) = take(rest, is_digit)?;
    let rest = &rest[len..];
    let styled = match rest.strip_prefix(':') {
        Some(style) if style.starts_with(['t', 'T', 'd', 'D', 'f', 'F', 'R']) => &rest[2..],
        Some(_) => return None,
        None => rest,
    };
    styled
        .starts_with('>')
        .then_some(tail.len() - styled.len() + 1)
}

/// Remove `opener…closer` pairs, keeping the content. This is PCRE's
/// `opener(.+?)closer`: the content has at least one byte, never crosses a line
/// break, and ends at the earliest closer. The closer may start inside the
/// opener's own repeated character (`******` keeps `**`). An opener without a
/// closer on its line is literal text.
fn pair(text: &str, opener: &str, closer: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(opener) {
        let content = &rest[start + opener.len()..];
        let line = content.split_once('\n').map_or(content, |(line, _)| line);
        let end = match line.find(closer) {
            // A closer at index 0 leaves no content; the first candidate
            // starts at index 1 and may overlap it.
            Some(0) => line
                .char_indices()
                .skip(1)
                .find(|(offset, _)| line[*offset..].starts_with(closer))
                .map(|(offset, _)| offset),
            found => found,
        };
        if let Some(end) = end {
            out.push_str(&rest[..start]);
            out.push_str(&line[..end]);
            rest = &line[end + closer.len()..];
        } else {
            out.push_str(&rest[..start + 1]);
            rest = &rest[start + 1..];
        }
    }
    out.push_str(rest);
    out
}

/// A non-empty run of bytes other than `stop`, followed by `stop`, as in
/// PCRE's negated character classes. Returns the run and the text after `stop`.
fn run(text: &str, stop: u8) -> Option<(&str, &str)> {
    let len = text.bytes().position(|byte| byte == stop)?;
    (len > 0).then(|| (&text[..len], &text[len + 1..]))
}

/// Remove `[label](destination)`, keeping the label, as in
/// `\[([^\]]+)\]\([^)]+\)`. Both runs may contain line breaks.
fn links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        let after = &rest[start + 1..];
        let link = run(after, b']').and_then(|(label, after)| {
            let (_, after) = run(after.strip_prefix('(')?, b')')?;
            Some((label, after))
        });
        // Not a link: this bracket is literal text. Keep scanning after it.
        let Some((label, after)) = link else {
            out.push_str(&rest[..start + 1]);
            rest = after;
            continue;
        };
        out.push_str(&rest[..start]);
        out.push_str(label);
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Remove the backticks of inline code, as in `` `([^`]+)` ``. Backticks pair
/// up one by one from the left, so a fence loses one tick to the text after it.
fn inline_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let Some((code, after)) = run(after, b'`') else {
            out.push_str(&rest[..start + 1]);
            rest = after;
            continue;
        };
        out.push_str(&rest[..start]);
        out.push_str(code);
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn php_text_projection_strips_discord_syntax_in_php_order() {
        assert_eq!(
            plain_text(
                "Ping <@!1> and <@2>, in <#3>, role <@&4>, emoji <:party:5> and <a:wave:6>, at <t:7:F> or <t:7>, spoiler ||secret||."
            ),
            "Ping @1 and @2, in #3, role @&4, emoji :party: and :wave:, at (timestamp) or (timestamp), spoiler secret."
        );
        // PHP leaves underline and underscores alone, strips bold inside link
        // labels before the link itself, and lets a fence lose one backtick.
        assert_eq!(
            plain_text("__u__ ```js\nx\n``` _i_ [a](u) **b** *c* ~~d~~ `e` [**f**](u)"),
            "__u__ ``js\nx\n` _i_ a b c d e` f"
        );
        assert_eq!(plain_text("***bold***"), "bold");
        assert_eq!(plain_text("******"), "**");
        assert_eq!(plain_text("**a****b**"), "ab");
        assert_eq!(
            plain_text("[x]() [y] [z](a\nb) `a\nb` `` "),
            "[x]() [y] z a\nb `` "
        );
        assert_eq!(
            plain_text("<@a-b> <@&> <:x:> <t:x> <t:1:Q> <"),
            "<@a-b> <@&> <:x:> <t:x> <t:1:Q> <"
        );
    }
}
