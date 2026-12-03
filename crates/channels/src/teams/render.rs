//! Teams Markdown and Adaptive Card 1.4 payloads. Application labels, values
//! and fallback text are display data. Callback IDs remain opaque.

use serde_json::{Value, json};

use crate::{Block, ButtonAction, Card, Content, RichText, Span, connector_http::safe_web_url};

/// Maximum Teams message size, including the serialized activity envelope.
pub const MESSAGE_BYTES: usize = 100 * 1024;

/// Render Teams Markdown using the subset shared by chat and card text.
pub fn render_markdown(text: &RichText) -> String {
    text.0
        .iter()
        .map(|block| match block {
            Block::Paragraph(spans) => render_spans(spans),
            Block::Heading(spans) => format!("**{}**", render_spans(spans)),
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

/// Escape literal data before adding provider formatting.
fn render_spans(spans: &[Span]) -> String {
    spans
        .iter()
        .map(|span| match span {
            Span::Text(text) => escape(text),
            Span::Bold(text) => format!("**{}**", escape(text)),
            Span::Italic(text) => format!("*{}*", escape(text)),
            Span::Strike(text) => format!("~~{}~~", escape(text)),
            Span::Code(text) => format!("`{}`", text.replace('`', "ˋ").replace(['\r', '\n'], " ")),
            Span::Link { label, url } if safe_web_url(url) => {
                format!(
                    "[{}]({})",
                    escape(label),
                    url.replace('(', "%28").replace(')', "%29")
                )
            }
            Span::Link { label, .. } => escape(label),
        })
        .collect()
}

/// Escape delimiters that can change the structure of text or form a mention.
fn escape(text: &str) -> String {
    let mut result = String::new();
    for ch in text.chars() {
        match ch {
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '&' => result.push_str("&amp;"),
            '\\' | '`' | '*' | '_' | '~' | '[' | ']' | '(' | ')' | '#' | '!' | '-' | '+' | '.' => {
                result.push('\\');
                result.push(ch);
            }
            _ => result.push(ch),
        }
    }
    result
}

/// Render an Adaptive Card with compatibility submit actions and a plain
/// fallback for clients that cannot display the card.
pub fn render_card(card: &Card) -> Value {
    let summary = card.fallback();
    let body: Vec<_> = summary
        .0
        .iter()
        .filter_map(|block| {
            let text = render_markdown(&RichText(vec![block.clone()]));
            (!text.is_empty()).then(|| json!({"type": "TextBlock", "wrap": true, "text": text}))
        })
        .collect();
    let actions: Vec<_> = card
        .buttons
        .iter()
        .flatten()
        .filter_map(|button| match &button.action {
            ButtonAction::Callback(id) if !id.is_empty() => {
                let data = json!({"actionId": id});
                Some(json!({
                    "type": "Action.Execute", "title": button.label, "verb": "opencompany_action",
                    "data": data,
                    "fallback": {"type": "Action.Submit", "title": button.label, "data": data},
                }))
            }
            ButtonAction::Link(url) if safe_web_url(url) => Some(json!({
                "type": "Action.OpenUrl", "title": button.label, "url": url,
            })),
            _ => None,
        })
        .collect();
    json!({
        "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
        "type": "AdaptiveCard", "version": "1.4", "fallbackText": summary.plain(),
        "body": body, "actions": actions,
    })
}

/// Embed the Adaptive Card in a Bot Framework message activity.
pub(super) fn activity(content: &Content) -> Value {
    match content {
        Content::Text(text) => {
            json!({"type": "message", "textFormat": "markdown", "text": render_markdown(text)})
        }
        Content::Card(card) => json!({
            "type": "message", "textFormat": "plain", "text": card.fallback().plain(),
            "attachments": [{
                "contentType": "application/vnd.microsoft.card.adaptive",
                "content": render_card(card),
            }],
        }),
    }
}
