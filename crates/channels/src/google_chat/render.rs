//! Google Chat text markup and cardsV2. Card text allows basic HTML, so it
//! has separate escapes from plain Chat text and button titles.

use serde_json::{Value, json};

use crate::{Block, ButtonAction, Card, Content, Error, RichText, Span, connector_http::safe_web_url};

/// Maximum payload bytes for a Google Chat message, including its cards.
pub const MESSAGE_BYTES: usize = 32_000;

pub(super) const MARKUP_SYNTAX: &str = "MARKUP_SYNTAX_CHAT";

/// Render semantic text in Chat's text markup dialect.
pub fn render_text(text: &RichText) -> String {
    text.0
        .iter()
        .map(|block| match block {
            Block::Paragraph(spans) => render_spans(spans),
            Block::Heading(spans) => format!("*{}*", render_spans(spans)),
            Block::Quote(spans) => render_spans(spans)
                .lines()
                .map(|line| format!("> {line}"))
                .collect::<Vec<_>>()
                .join("\n"),
            Block::Bullet(spans) => format!("• {}", render_spans(spans)),
            Block::Code(code) => format!("```\n{}\n```", code.replace("```", "ˋˋˋ")),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render spans and prevent display labels from becoming Chat mention syntax.
fn render_spans(spans: &[Span]) -> String {
    spans
        .iter()
        .map(|span| match span {
            Span::Text(text) => literal(text),
            Span::Bold(text) => format!("*{}*", literal(text)),
            Span::Italic(text) => format!("_{}_", literal(text)),
            Span::Strike(text) => format!("~{}~", literal(text)),
            Span::Code(text) => format!("`{}`", text.replace('`', "ˋ").replace(['\n', '\r'], " ")),
            Span::Link { label, url } if safe_web_url(url) => {
                let url = url.replace('|', "%7C").replace('<', "%3C").replace('>', "%3E");
                format!(
                    "<{url}|{}>",
                    literal(label).replace('|', "｜").replace(['\n', '\r'], " ")
                )
            }
            Span::Link { label, .. } => literal(label),
        })
        .collect()
}

/// Chat markup has no general literal escape. Use display equivalents for
/// structural characters rather than generating a mention or injecting markup.
pub(super) fn literal(text: &str) -> String {
    text.replace('<', "‹")
        .replace('>', "›")
        .replace('*', "＊")
        .replace('_', "＿")
        .replace('~', "～")
        .replace('`', "ˋ")
}

/// Escape card TextParagraph HTML, retaining line breaks.
fn card_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\n', "<br>")
}

/// Produce a Chat message with cardsV2 and a human-readable notification fallback.
pub fn render_card(card: &Card) -> Value {
    let fallback = card.fallback().plain();
    let mut widgets = vec![json!({"textParagraph": {"text": card_text(&fallback)}})];
    for row in &card.buttons {
        let buttons: Vec<_> = row
            .iter()
            .filter_map(|button| {
                let on_click = match &button.action {
                    ButtonAction::Callback(id) if !id.is_empty() => json!({
                        "action": {"function": "opencompany_action", "parameters": [{"key": "actionId", "value": id}]},
                    }),
                    ButtonAction::Link(url) if safe_web_url(url) => json!({"openLink": {"url": url}}),
                    _ => return None,
                };
                Some(json!({"text": button.label, "onClick": on_click}))
            })
            .collect();
        if !buttons.is_empty() {
            widgets.push(json!({"buttonList": {"buttons": buttons}}));
        }
    }
    json!({
        "fallbackText": fallback,
        "cardsV2": [{"cardId": "opencompany", "card": {"sections": [{"widgets": widgets}]}}],
    })
}

/// Render the writable fields of a new message.
pub(super) fn message(content: &Content) -> Value {
    match content {
        Content::Text(text) => json!({"text": render_text(text), "markupSyntax": MARKUP_SYNTAX}),
        Content::Card(card) => render_card(card),
    }
}

/// Apply the envelope's byte budget after adding envelope fields.
pub(super) fn check_size(body: &Value) -> Result<(), Error> {
    if body.to_string().len() > MESSAGE_BYTES {
        return Err(Error::Invalid("Google Chat message size"));
    }
    Ok(())
}
