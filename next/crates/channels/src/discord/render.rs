//! Render semantic content as Discord markdown, embeds and action rows.
//!
//! Application-owned text is display data: every character that could start
//! formatting, a mention, a timestamp or a masked link is escaped. PHP passed
//! message text through unescaped, so a reply that echoed `@everyone` pinged
//! the whole server; sends also carry `allowed_mentions` with an empty parse
//! list, so no content can ever notify anyone.

use serde_json::{Value, json};

use crate::{Block, Button, ButtonAction, Card, CardKind, Content, Error, RichText, Span};

/// Discord "blurple", the color Chatogrator gives every card.
const BLURPLE: u64 = 0x5865F2;

// Discord's documented component, embed and button limits.
const ACTION_ROW: u64 = 1;
const BUTTON: u64 = 2;
const BUTTON_SECONDARY: u64 = 2;
const BUTTON_LINK: u64 = 5;
const MAX_ROWS: usize = 5;
const MAX_BUTTONS_PER_ROW: usize = 5;
const MAX_BUTTON_LABEL: usize = 80;
const MAX_CUSTOM_ID_BYTES: usize = 100;
const MAX_LINK_URL_BYTES: usize = 512;
const MAX_EMBED_TITLE: usize = 256;
const MAX_EMBED_DESCRIPTION: usize = 4096;
const MAX_EMBED_TOTAL: usize = 6000;
const MAX_FIELD_NAME: usize = 256;
const MAX_FIELD_VALUE: usize = 1024;
const MAX_FIELDS: usize = 25;

/// A zero-width character that breaks a markup token without changing what is
/// displayed. It is only used inside code, where Discord offers no escape.
const ZERO_WIDTH_SPACE: &str = "\u{200b}";

/// Escape text for Discord's markdown. Discord's parser consumes the
/// backslash, so the text is displayed verbatim: emphasis, code, spoilers,
/// quotes, headers, the angle-bracket syntax (mentions, custom emoji,
/// timestamps) and masked links cannot start. A `-` only escapes where it
/// would open a bullet, at the start of a line.
pub fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    // Only whitespace has been written on the current line of the input.
    let mut line_start = true;
    for c in text.chars() {
        match c {
            '\\' | '*' | '_' | '~' | '`' | '|' | '<' | '>' | '#' | '@' | '[' => {
                out.push('\\');
                out.push(c);
                line_start = false;
            }
            '-' if line_start => {
                out.push_str("\\-");
                line_start = false;
            }
            _ => {
                line_start = c == '\n' || (c.is_whitespace() && line_start);
                out.push(c);
            }
        }
    }
    out
}

/// Render semantic text as Discord markdown: bold headings, `>` quotes, `-`
/// bullets and fenced code blocks. This is what goes on the wire.
pub fn render_markdown(text: &RichText) -> String {
    text.0
        .iter()
        .map(|block| match block {
            Block::Paragraph(spans) => line(spans),
            // Discord renders headers only in very long messages; bold is the
            // heading that always renders.
            Block::Heading(spans) => {
                let line = line(spans);
                if line.is_empty() {
                    line
                } else {
                    format!("**{line}**")
                }
            }
            Block::Quote(spans) => line(spans)
                .split('\n')
                .map(|line| format!("> {line}"))
                .collect::<Vec<_>>()
                .join("\n"),
            Block::Bullet(spans) => format!("- {}", line(spans)),
            Block::Code(code) => code_block(code),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn line(spans: &[Span]) -> String {
    let mut out = String::new();
    for span in spans {
        match span {
            Span::Text(text) => out.push_str(&escape_markdown(text)),
            // An empty span would only add markers that Discord shows as text.
            Span::Bold(text) | Span::Italic(text) | Span::Strike(text) if !text.is_empty() => {
                let (open, close) = match span {
                    Span::Bold(_) => ("**", "**"),
                    Span::Italic(_) => ("*", "*"),
                    _ => ("~~", "~~"),
                };
                out.push_str(open);
                out.push_str(&escape_markdown(text));
                out.push_str(close);
            }
            Span::Code(code) => {
                out.push('`');
                out.push_str(&code.replace('`', &format!("`{ZERO_WIDTH_SPACE}")));
                out.push('`');
            }
            Span::Link { label, url } if web_url(url) => {
                out.push('[');
                out.push_str(&escape_markdown(label));
                out.push_str("](");
                out.push_str(&link_url(url));
                out.push(')');
            }
            // Only web URLs become links; anything else is displayed as its label.
            Span::Link { label, .. } => out.push_str(&escape_markdown(label)),
            Span::Bold(_) | Span::Italic(_) | Span::Strike(_) => {}
        }
    }
    out
}

fn code_block(code: &str) -> String {
    // A run of three backticks inside the code would close the block. Splitting
    // the run with an invisible character keeps every code byte visible.
    let code = code.replace("```", &format!("``{ZERO_WIDTH_SPACE}`"));
    let body = if code.is_empty() || code.ends_with('\n') {
        code
    } else {
        format!("{code}\n")
    };
    format!("```\n{body}```")
}

/// Discord's parser removes a backslash before punctuation in a link target,
/// so escaping the parentheses of a URL keeps it inside the destination.
fn link_url(url: &str) -> String {
    url.replace('(', "\\(").replace(')', "\\)")
}

/// Accept absolute web URLs only. This prevents active schemes and transport
/// ambiguities when the same card is reused across chat providers.
fn web_url(url: &str) -> bool {
    !url.chars().any(|c| c.is_control() || c.is_whitespace())
        && url::Url::parse(url).is_ok_and(|url| {
            matches!(url.scheme(), "https" | "http")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

/// Length Discord measures: UTF-16 code units. This over-counts characters
/// outside the basic plane, so an accepted value is always within the limit.
pub(super) fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Render a card as a one-element `embeds` array. Title and field text are
/// display data and are escaped; the body keeps its semantic formatting.
/// Every documented embed limit is checked here, before anything reaches I/O.
pub fn embeds(card: &Card) -> Result<Value, Error> {
    let mut description: Vec<String> = Vec::new();
    if let CardKind::Approval {
        reason,
        source,
        expires_in,
    } = &card.kind
    {
        description.push("**Approval needed**".into());
        description.push(format!("From: {}", escape_markdown(source)));
        description.push(format!("Why: {}", escape_markdown(reason)));
        if let Some(expires_in) = expires_in {
            description.push(format!("Button expiry: {}", escape_markdown(expires_in)));
        }
    }
    if !card.body.0.is_empty() {
        if !description.is_empty() {
            description.push(String::new());
        }
        description.push(render_markdown(&card.body));
    }
    let description = description.join("\n");

    let mut total = units(&card.title) + units(&description);
    for (name, value) in &card.fields {
        total += units(name) + units(value);
    }
    if units(&card.title) > MAX_EMBED_TITLE
        || units(&description) > MAX_EMBED_DESCRIPTION
        || card.fields.len() > MAX_FIELDS
        || card
            .fields
            .iter()
            .any(|(name, value)| units(name) > MAX_FIELD_NAME || units(value) > MAX_FIELD_VALUE)
        || total > MAX_EMBED_TOTAL
    {
        return Err(Error::Invalid("Discord embed size"));
    }

    let mut embed = json!({ "color": BLURPLE });
    if !card.title.is_empty() {
        embed["title"] = json!(escape_markdown(&card.title));
    }
    if !description.is_empty() {
        embed["description"] = json!(description);
    }
    if !card.fields.is_empty() {
        embed["fields"] = Value::Array(
            card.fields
                .iter()
                .map(|(name, value)| {
                    json!({ "name": escape_markdown(name), "value": escape_markdown(value), "inline": true })
                })
                .collect(),
        );
    }
    Ok(Value::Array(vec![embed]))
}

/// Render a card's buttons as a `components` array. Callback buttons use the
/// secondary style because the neutral card has no button color. The fallback
/// URL becomes a link button in the last row.
pub fn components(card: &Card) -> Result<Option<Value>, Error> {
    let mut rows: Vec<Vec<Value>> = Vec::new();
    for row in &card.buttons {
        if row.is_empty() {
            return Err(Error::Invalid("empty Discord button row"));
        }
        let mut buttons = Vec::new();
        for Button { label, action } in row {
            if label.is_empty() || units(label) > MAX_BUTTON_LABEL {
                return Err(Error::Invalid("Discord button label"));
            }
            let button = match action {
                ButtonAction::Callback(id) if (1..=MAX_CUSTOM_ID_BYTES).contains(&id.len()) => {
                    json!({ "type": BUTTON, "style": BUTTON_SECONDARY, "label": label, "custom_id": id })
                }
                ButtonAction::Link(url) if web_url(url) && url.len() <= MAX_LINK_URL_BYTES => {
                    json!({ "type": BUTTON, "style": BUTTON_LINK, "label": label, "url": url })
                }
                _ => return Err(Error::Invalid("Discord button action")),
            };
            buttons.push(button);
        }
        if buttons.len() > MAX_BUTTONS_PER_ROW {
            return Err(Error::Invalid("Discord button row size"));
        }
        rows.push(buttons);
    }
    if let Some(url) = card.fallback_url.as_deref().filter(|url| web_url(url)) {
        if url.len() > MAX_LINK_URL_BYTES {
            return Err(Error::Invalid("Discord button action"));
        }
        if rows.len() >= MAX_ROWS {
            return Err(Error::Invalid("Discord component row limit"));
        }
        rows.push(vec![json!({
            "type": BUTTON, "style": BUTTON_LINK, "label": "Open in OpenCompany", "url": url,
        })]);
    }
    if rows.is_empty() {
        return Ok(None);
    }
    Ok(Some(Value::Array(
        rows.into_iter()
            .map(|components| json!({ "type": ACTION_ROW, "components": components }))
            .collect(),
    )))
}

/// Markdown for text content. Cards are rendered by [`embeds`] and
/// [`components`]; a card is never silently flattened into text.
pub(super) fn text(content: &Content) -> Result<String, Error> {
    match content {
        Content::Text(text) => Ok(render_markdown(text)),
        Content::Card(_) => Err(Error::Invalid("expected Discord text content")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(spans: Vec<Span>) -> Block {
        Block::Paragraph(spans)
    }

    fn text(value: &str) -> Span {
        Span::Text(value.into())
    }

    #[test]
    fn escapes_every_markup_opener_and_line_start_bullet() {
        assert_eq!(
            escape_markdown("a\\b *c* _d_ ~e~ `f` |g| <h> #i @j [k] (l) -m"),
            "a\\\\b \\*c\\* \\_d\\_ \\~e\\~ \\`f\\` \\|g\\| \\<h\\> \\#i \\@j \\[k] (l) -m"
        );
        assert_eq!(
            escape_markdown("- item\n  - nested\nx - y"),
            "\\- item\n  \\- nested\nx - y"
        );
    }

    #[test]
    fn renders_blocks_and_only_web_links() {
        let rich = RichText(vec![
            Block::Heading(vec![text("Results")]),
            line(vec![]),
            line(vec![Span::Bold("Check".into()), text(" & <raw>")]),
            Block::Bullet(vec![
                text("a "),
                Span::Code("code<>`".into()),
                text(" line"),
            ]),
            Block::Quote(vec![text("quoted\nagain")]),
            line(vec![Span::Link {
                label: "View".into(),
                url: "https://example.test/?a=1&b=2)".into(),
            }]),
            line(vec![Span::Link {
                label: "<x>".into(),
                url: "javascript:alert(1)".into(),
            }]),
            Block::Code("x\n```".into()),
        ]);
        assert_eq!(
            render_markdown(&rich),
            "**Results**\n\n**Check** & \\<raw\\>\n- a `code<>`\u{200b}` line\n> quoted\n> again\n[View](https://example.test/?a=1&b=2\\))\n\\<x\\>\n```\nx\n``\u{200b}`\n```"
        );
    }

    #[test]
    fn approval_card_becomes_an_embed_with_link_fallback() {
        let card = Card {
            kind: CardKind::Approval {
                source: "Iris & Forge".into(),
                reason: "Share @everyone the summary.".into(),
                expires_in: Some("30 minutes".into()),
            },
            title: "Send status update".into(),
            fields: vec![("Risk".into(), "high".into())],
            body: RichText::default(),
            buttons: vec![],
            fallback_url: Some("https://example.test/approvals/1".into()),
        };
        assert_eq!(
            embeds(&card),
            Ok(json!([{
                "color": BLURPLE,
                "title": "Send status update",
                "description": "**Approval needed**\nFrom: Iris & Forge\nWhy: Share \\@everyone the summary.\nButton expiry: 30 minutes",
                "fields": [{ "name": "Risk", "value": "high", "inline": true }],
            }]))
        );
        assert_eq!(
            components(&card),
            Ok(Some(json!([{ "type": 1, "components": [{
                "type": 2, "style": 5, "label": "Open in OpenCompany", "url": "https://example.test/approvals/1",
            }] }])))
        );
        assert_eq!(
            embeds(&Card {
                title: "x".repeat(257),
                ..card.clone()
            }),
            Err(Error::Invalid("Discord embed size"))
        );
        assert_eq!(
            components(&Card {
                buttons: vec![vec![]],
                ..card
            }),
            Err(Error::Invalid("empty Discord button row"))
        );
    }
}
