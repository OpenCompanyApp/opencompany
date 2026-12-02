//! Translate semantic content to Slack's mrkdwn and Block Kit. Incoming
//! provider text is projected to Markdown for conversation consumers.

use serde_json::{Value, json};
use url::Url;

use crate::{Block, ButtonAction, Card, CardKind, Error, RichText, Span};

/// Render Slack mrkdwn without implicitly creating mentions from display text.
pub fn render_mrkdwn(text: &RichText) -> String {
    text.0
        .iter()
        .map(render_block)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render one block, keeping authored Slack syntax separate from escaped data.
fn render_block(block: &Block) -> String {
    match block {
        Block::Paragraph(spans) => render_spans(spans),
        Block::Heading(spans) => styled(&render_spans(spans), '*'),
        Block::Quote(spans) => render_spans(spans)
            .split('\n')
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n"),
        Block::Bullet(spans) => format!("• {}", render_spans(spans)),
        // Slack has no backtick escape inside fences, so an embedded fence
        // uses visually similar grave accents to keep the surrounding fence intact.
        Block::Code(code) => format!("```\n{}\n```", escape(code).replace("```", "ˋˋˋ")),
    }
}

/// Render only explicit spans as formatting or native links.
fn render_spans(spans: &[Span]) -> String {
    spans
        .iter()
        .map(|span| match span {
            Span::Text(text) => escape(text),
            Span::Bold(text) => styled(&escape(text), '*'),
            Span::Italic(text) => styled(&escape(text), '_'),
            Span::Strike(text) => styled(&escape(text), '~'),
            Span::Code(text) => styled(
                &escape(text).replace('`', "ˋ").replace(['\n', '\r'], " "),
                '`',
            ),
            Span::Link { label, url } => link(label, url),
        })
        .collect()
}

/// Slack delimiters must touch their content, so preserve surrounding whitespace outside.
fn styled(text: &str, marker: char) -> String {
    let core = text.trim();
    if core.is_empty() {
        return text.into();
    }
    let start = text.len() - text.trim_start().len();
    let end = text.trim_end().len();
    format!("{}{marker}{core}{marker}{}", &text[..start], &text[end..])
}

/// Slack decodes these three control characters. Other entities would display as written.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Decode exactly one layer of the three entities Slack documents.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Validate destinations before interpolating any Slack link syntax. Reject
/// userinfo and raw whitespace in web URLs instead of letting the parser repair it.
fn safe_link(text: &str, mail: bool) -> bool {
    !text.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        && Url::parse(text).is_ok_and(|url| match url.scheme() {
            "http" | "https" => {
                url.host_str().is_some() && url.username().is_empty() && url.password().is_none()
            }
            "mailto" => mail && !url.path().is_empty(),
            _ => false,
        })
}

/// Escape the link delimiter in destinations and labels without changing the address.
fn link(label: &str, url: &str) -> String {
    if !safe_link(url, true) {
        return escape(label);
    }
    let url = escape(
        &url.replace('|', "%7C")
            .replace('<', "%3C")
            .replace('>', "%3E"),
    );
    let label = escape(&label.replace('|', "¦").replace(['\n', '\r'], " "));
    if label.is_empty() {
        format!("<{url}>")
    } else {
        format!("<{url}|{label}>")
    }
}

fn plain(text: &str) -> Value {
    json!({"type": "plain_text", "text": text, "emoji": true})
}

fn mrkdwn(text: &str) -> Value {
    json!({"type": "mrkdwn", "text": text, "verbatim": true})
}

/// Reject content that cannot fit a Slack block without losing meaningful data.
fn bounded(value: &str, max: usize, field: &'static str) -> Result<(), Error> {
    if value.trim().is_empty() || value.chars().take(max + 1).count() > max {
        return Err(Error::Invalid(field));
    }
    Ok(())
}

fn section(text: &str) -> Result<Value, Error> {
    bounded(text, 3000, "Slack section text")?;
    Ok(json!({"type": "section", "text": mrkdwn(text)}))
}

/// Render a card into message blocks. The caller also sends the semantic
/// fallback as top-level text for notifications and assistive clients.
pub fn render_card(card: &Card) -> Result<Vec<Value>, Error> {
    let mut fields = Vec::new();
    let approval = matches!(card.kind, CardKind::Approval { .. });
    let title = if approval {
        "Approval needed"
    } else {
        &card.title
    };
    bounded(title, 150, "Slack card title")?;
    let mut blocks = vec![json!({"type": "header", "text": plain(title)})];
    if let CardKind::Approval {
        reason,
        source,
        expires_in,
    } = &card.kind
    {
        blocks.push(section(&styled(&escape(&card.title), '*'))?);
        fields.extend([("From", source.as_str()), ("Why", reason.as_str())]);
        if let Some(expiry) = expires_in {
            fields.push(("Button expiry", expiry));
        }
    }
    fields.extend(
        card.fields
            .iter()
            .map(|(label, value)| (label.as_str(), value.as_str())),
    );
    for chunk in fields.chunks(10) {
        let fields = chunk
            .iter()
            .map(|(label, value)| {
                let text = format!("{}\n{}", styled(&escape(label), '*'), escape(value));
                bounded(&text, 2000, "Slack card field")?;
                Ok(mrkdwn(&text))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        blocks.push(json!({"type": "section", "fields": fields}));
    }

    let mut body = String::new();
    for block in &card.body.0 {
        let rendered = render_block(block);
        if rendered.trim().is_empty() {
            continue;
        }
        let separate = matches!(block, Block::Code(_));
        if !body.is_empty()
            && (separate || body.chars().count() + 1 + rendered.chars().count() > 3000)
        {
            blocks.push(section(&std::mem::take(&mut body))?);
        }
        if separate {
            blocks.push(section(&rendered)?);
        } else {
            if !body.is_empty() {
                body.push('\n');
            }
            body.push_str(&rendered);
        }
    }
    if !body.is_empty() {
        blocks.push(section(&body)?);
    }

    if card.buttons.iter().any(|row| !row.is_empty()) {
        blocks.push(json!({"type": "divider"}));
    }
    for (row_index, row) in card
        .buttons
        .iter()
        .enumerate()
        .filter(|(_, row)| !row.is_empty())
    {
        if row.len() > 25 {
            return Err(Error::Invalid("Slack actions row size"));
        }
        let elements = row
            .iter()
            .enumerate()
            .map(|(index, button)| {
                bounded(&button.label, 75, "Slack button label")?;
                let mut element = json!({
                    "type": "button",
                    "text": plain(&button.label),
                    "action_id": format!("oc_{row_index}_{index}"),
                });
                match &button.action {
                    ButtonAction::Callback(value) => {
                        bounded(value, 2000, "Slack button value")?;
                        element["value"] = json!(value);
                    }
                    ButtonAction::Link(url) => {
                        bounded(url, 3000, "Slack button URL")?;
                        if !safe_link(url, false) {
                            return Err(Error::Invalid("Slack button URL"));
                        }
                        element["url"] = json!(url);
                    }
                }
                Ok(element)
            })
            .collect::<Result<Vec<_>, Error>>()?;
        blocks.push(json!({"type": "actions", "elements": elements}));
    }
    if let Some(url) = &card.fallback_url {
        if !safe_link(url, false) {
            return Err(Error::Invalid("Slack card URL"));
        }
        let text = link("Open in OpenCompany", url);
        bounded(&text, 3000, "Slack card URL")?;
        blocks.push(json!({"type": "context", "elements": [mrkdwn(&text)]}));
    }
    if blocks.len() > 50 {
        return Err(Error::Invalid("Slack card block count"));
    }
    Ok(blocks)
}

/// Convert Slack mentions, links, bold and strike to readable Markdown.
/// Interpret the native angle syntax before decoding HTML entities so escaped
/// literal text cannot turn into a provider mention.
pub fn to_markdown(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find(['<', '`']) {
        output.push_str(&markdown_styles(&rest[..index]));
        rest = &rest[index..];
        if let Some(after) = rest.strip_prefix('<') {
            if let Some(end) = after
                .find(['<', '>', '`'])
                .filter(|end| after[*end..].starts_with('>'))
                && let Some(reference) = markdown_reference(&after[..end])
            {
                output.push_str(&reference);
                rest = &after[end + 1..];
                continue;
            }
        } else {
            let fence = if rest.starts_with("```") { "```" } else { "`" };
            let after = &rest[fence.len()..];
            if let Some(end) = after.find(fence) {
                let end = fence.len() + end + fence.len();
                output.push_str(&rest[..end]);
                rest = &rest[end..];
                continue;
            }
            output.push_str(rest);
            return unescape(&output);
        }
        output.push('<');
        rest = &rest[1..];
    }
    output.push_str(&markdown_styles(rest));
    unescape(&output)
}

/// Translate named Slack entities and links with optional display labels.
fn markdown_reference(reference: &str) -> Option<String> {
    let (target, label) = reference
        .split_once('|')
        .map_or((reference, None), |(target, label)| (target, Some(label)));
    if let Some(id) = target.strip_prefix('@') {
        return Some(format!("@{}", label.unwrap_or(id)));
    }
    if let Some(id) = target.strip_prefix('#') {
        return Some(format!("#{}", label.unwrap_or(id)));
    }
    if let Some(id) = target.strip_prefix("!subteam^") {
        return Some(label.map_or_else(|| format!("@{id}"), str::to_owned));
    }
    if target.starts_with("!date^") {
        return label.map(str::to_owned);
    }
    if let Some(mention @ ("here" | "channel" | "everyone")) = target.strip_prefix('!') {
        return Some(format!("@{mention}"));
    }
    if !safe_link(&unescape(target), true) {
        return None;
    }
    Some(match label {
        Some(label) => {
            let label = markdown_styles(label)
                .replace('[', "\\[")
                .replace(']', "\\]");
            // Markdown destinations cannot contain unbalanced parentheses.
            let target = target.replace('(', "%28").replace(')', "%29");
            format!("[{label}]({target})")
        }
        None => target.into(),
    })
}

/// Double paired single delimiters outside code, preserving literal runs and
/// delimiters that do not touch the text on their styled side.
fn markdown_styles(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find(['*', '~']) {
        output.push_str(&rest[..index]);
        rest = &rest[index..];
        let marker = if rest.starts_with('*') { '*' } else { '~' };
        let after = rest.trim_start_matches(marker);
        let run = rest.len() - after.len();
        if run == 1
            && after.starts_with(|ch: char| !ch.is_whitespace())
            && let Some(end) = after.find(marker)
            && !after[..end].ends_with(char::is_whitespace)
            && !after[end + 1..].starts_with(marker)
        {
            output.push_str(&format!(
                "{marker}{marker}{}{marker}{marker}",
                &after[..end]
            ));
            rest = &after[end + 1..];
        } else {
            output.push_str(&rest[..run]);
            rest = after;
        }
    }
    output.push_str(rest);
    output
}
