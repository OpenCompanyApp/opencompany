//! Render application-owned semantic content and legacy PHP card/message text.
//! User text never enters the wire as pre-trusted Telegram markup.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde_json::{Value, json};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::{Block, Button, ButtonAction, Card, CardKind, Content, Error, RichText, Span};

/// Escape a literal for Telegram's HTML text and quoted-attribute contexts.
pub fn escape_html(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        out.push_str(match c {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#039;",
            _ => {
                out.push(c);
                continue;
            }
        });
    }
    out
}

/// Escape a literal in the ordinary MarkdownV2 text context.
pub fn escape_markdown_v2(text: &str) -> String {
    escape_markdown(text, r"_*[]()~`>#+-=|{}.!\")
}

fn escape_markdown(text: &str, reserved: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if reserved.contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Accept absolute web URLs only. This prevents active schemes and transport
/// ambiguities when the same card is reused across chat providers.
pub(super) fn web_url(url: &str) -> bool {
    !url.chars().any(|c| c.is_control() || c.is_whitespace())
        && url::Url::parse(url).is_ok_and(|url| {
            matches!(url.scheme(), "https" | "http")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

/// Render semantic text with balanced Telegram HTML tags.
pub fn render_html(text: &RichText) -> String {
    render_blocks(text, false)
}

/// Render semantic text using MarkdownV2, including its distinct code and link
/// escape rules. The default Bot API adapter sends HTML.
pub fn render_markdown_v2(text: &RichText) -> String {
    render_blocks(text, true)
}

fn render_blocks(text: &RichText, markdown: bool) -> String {
    text.0
        .iter()
        .map(|block| {
            let spans = match block {
                Block::Paragraph(spans)
                | Block::Heading(spans)
                | Block::Bullet(spans)
                | Block::Quote(spans) => spans,
                Block::Code(code) => {
                    return if markdown {
                        format!("```\n{}```", escape_markdown(code, r"`\"))
                    } else {
                        format!("<pre>{}</pre>", escape_html(code))
                    };
                }
            };
            let line: String = spans
                .iter()
                .map(|span| render_span(span, markdown))
                .collect();
            match (block, markdown) {
                (Block::Heading(_), false) => format!("<b>{line}</b>"),
                (Block::Heading(_), true) => format!("*{line}*"),
                (Block::Quote(_), false) => format!("<blockquote>{line}</blockquote>"),
                (Block::Quote(_), true) => line
                    .split('\n')
                    .map(|line| format!(">{line}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                (Block::Bullet(_), _) => format!("• {line}"),
                _ => line,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_span(span: &Span, markdown: bool) -> String {
    let escaped = if markdown {
        escape_markdown_v2(span.label())
    } else {
        escape_html(span.label())
    };
    if span.label().is_empty() {
        return escaped;
    }
    match (span, markdown) {
        (Span::Bold(_), false) => format!("<b>{escaped}</b>"),
        (Span::Italic(_), false) => format!("<i>{escaped}</i>"),
        (Span::Strike(_), false) => format!("<s>{escaped}</s>"),
        (Span::Code(_), false) => format!("<code>{escaped}</code>"),
        (Span::Link { url, .. }, false) if web_url(url) => {
            format!("<a href=\"{}\">{escaped}</a>", escape_html(url))
        }
        (Span::Bold(_), true) => format!("*{escaped}*"),
        (Span::Italic(_), true) => format!("_{escaped}_"),
        (Span::Strike(_), true) => format!("~{escaped}~"),
        (Span::Code(code), true) => format!("`{}`", escape_markdown(code, r"`\")),
        (Span::Link { url, .. }, true) if web_url(url) => {
            format!("[{escaped}]({})", escape_markdown(url, r")\"))
        }
        _ => escaped,
    }
}

/// Render a provider-neutral card into a PHP-compatible Telegram body.
fn native_card(card: &Card) -> RichText {
    let title = Block::Heading(vec![Span::Text(card.title.clone())]);
    let mut blocks = if let CardKind::Approval {
        reason,
        source,
        expires_in,
    } = &card.kind
    {
        let mut blocks = vec![
            Block::Heading(vec![Span::Text("Approval needed".into())]),
            Block::Paragraph(Vec::new()),
            title,
        ];
        blocks.extend(
            card.fields
                .iter()
                .map(|(key, value)| line(format!("{key}: {value}"))),
        );
        blocks.push(line(format!("Requester: {source}")));
        if let Some(expires_in) = expires_in {
            blocks.push(line(format!("Button expiry: {expires_in}")));
        }
        blocks.push(Block::Paragraph(Vec::new()));
        blocks.push(line(limit_width(reason, 700)));
        blocks
    } else {
        let mut blocks = vec![title];
        if !card.fields.is_empty() {
            blocks.push(Block::Paragraph(Vec::new()));
            blocks.extend(card.fields.iter().map(|(key, value)| {
                if card_label(key) {
                    Block::Paragraph(vec![
                        Span::Bold(format!("{key}:")),
                        Span::Text(format!(" {value}")),
                    ])
                } else {
                    line(format!("{key}: {value}"))
                }
            }));
        }
        blocks
    };
    if !card.body.0.is_empty() {
        blocks.push(Block::Paragraph(Vec::new()));
        blocks.extend(card.body.0.clone());
    }
    if let Some(url) = &card.fallback_url {
        blocks.push(Block::Paragraph(vec![Span::Link {
            label: "Open in OpenCompany".into(),
            url: url.clone(),
        }]));
    }
    RichText(blocks)
}

fn line(text: String) -> Block {
    Block::Paragraph(vec![Span::Text(text)])
}

/// Return both the rendered HTML and a visibility-equivalent plain fallback.
pub(super) fn render_content(content: &Content) -> (String, String) {
    match content {
        Content::Text(text) => (render_html(text), text.plain()),
        Content::Card(card) => {
            let text = native_card(card);
            (render_html(&text), text.plain())
        }
    }
}

/// Build Telegram's inline keyboard, validating callback byte length and URLs
/// before making a request. Callback IDs remain app-owned and authorization is
/// rechecked by the app when the user presses the button.
pub(super) fn keyboard(content: &Content) -> Result<Option<Value>, Error> {
    let Content::Card(card) = content else {
        return Ok(None);
    };
    if card.buttons.is_empty() {
        return Ok(None);
    }
    let rows = card
        .buttons
        .iter()
        .map(|row| {
            if row.is_empty() {
                return Err(Error::Invalid("empty Telegram button row"));
            }
            row.iter()
                .map(|Button { label, action }| {
                    if label.is_empty() {
                        return Err(Error::Invalid("empty Telegram button label"));
                    }
                    match action {
                        ButtonAction::Callback(data) if (1..=64).contains(&data.len()) => {
                            Ok(json!({ "text": label, "callback_data": data }))
                        }
                        ButtonAction::Link(url) if web_url(url) => {
                            Ok(json!({ "text": label, "url": url }))
                        }
                        _ => Err(Error::Invalid("Telegram button action")),
                    }
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(json!({ "inline_keyboard": rows })))
}

/// Port of the PHP card-line formatter for previously persisted plain cards.
pub fn legacy_card_html(text: &str) -> String {
    let mut output = Vec::new();
    let mut characters = 0;
    let mut has_title = false;
    let mut truncated = false;
    let normalized = text.trim().replace("\r\n", "\n").replace('\r', "\n");
    for (index, line) in normalized.split('\n').enumerate() {
        if index >= 48 {
            truncated = true;
            break;
        }
        let line = line.trim();
        let bounded;
        let line = if line.chars().count() > 220 {
            bounded = limit_width(line, 220);
            truncated = true;
            &bounded
        } else {
            line
        };
        characters += line.chars().count() + 1;
        if characters > 3400 {
            truncated = true;
            break;
        }
        let rendered = if line.is_empty() {
            String::new()
        } else if !has_title {
            has_title = true;
            format!("<b>{}</b>", escape_html(line))
        } else if let Some(bullet) = line.strip_prefix("- ") {
            format!("• {}", escape_html(bullet))
        } else if section_heading(line) {
            format!("<b>{}</b>", escape_html(line))
        } else if let Some((label, value)) =
            line.split_once(':').filter(|(label, _)| card_label(label))
        {
            format!(
                "<b>{}:</b> {}",
                escape_html(label),
                escape_html(value.trim_start())
            )
        } else {
            escape_html(line)
        };
        output.push(rendered);
    }
    if truncated {
        while output.last().is_some_and(String::is_empty) {
            output.pop();
        }
        output.extend([
            String::new(),
            "More detail is available in OpenCompany.".into(),
        ]);
    }
    output.join("\n")
}

fn section_heading(line: &str) -> bool {
    !line.contains([':', '.', '/'])
        && line.chars().count() <= 40
        && line
            .split(|c: char| !c.is_ascii_alphabetic() && c != '\'' && c != '-')
            .filter(|s| s.bytes().any(|c| c.is_ascii_alphabetic()))
            .count()
            <= 4
}

fn card_label(label: &str) -> bool {
    (2..=42).contains(&label.len())
        && label == label.trim()
        && label.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
        && label
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" ()/-".contains(&c))
}

fn limit_width(text: &str, limit: usize) -> String {
    if text.width() <= limit {
        return text.into();
    }
    let mut width = 0;
    let end = text
        .char_indices()
        .find_map(|(offset, c)| {
            width += c.width().unwrap_or(0);
            (width > limit).then_some(offset)
        })
        .unwrap_or(text.len());
    format!("{}...", text[..end].trim_end())
}

/// Render legacy markdown replies with PHP's headings, bullets, code, quotes,
/// and table layout. Raw markup is escaped and only web URLs become links.
pub fn legacy_markdown_html(markdown: &str) -> String {
    let mut output = Vec::new();
    let mut lines = markdown.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(fence) = line.strip_prefix("```") {
            let (_, rest) = fence.split_at(
                fence
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .unwrap_or(fence.len()),
            );
            let mut code = rest.to_owned();
            if let Some((contents, _)) = code.split_once("```") {
                output.push(format!("<pre>{}</pre>", escape_html(contents.trim())));
                continue;
            }
            for next in lines.by_ref() {
                code.push('\n');
                if let Some((contents, _)) = next.split_once("```") {
                    code.push_str(contents);
                    break;
                }
                code.push_str(next);
            }
            output.push(format!("<pre>{}</pre>", escape_html(code.trim())));
        } else if table_row(line) && lines.peek().is_some_and(|next| table_divider(next)) {
            lines.next();
            let mut rows = vec![table_cells(line)];
            while lines.peek().is_some_and(|row| table_row(row)) {
                if let Some(row) = lines.next() {
                    rows.push(table_cells(row));
                }
            }
            output.push(format!("<pre>{}</pre>", escape_html(&format_table(&rows))));
        } else if line.trim_end().len() >= 3 && line.trim_end().bytes().all(|c| b"-*_".contains(&c))
        {
            output.push("───".into());
        } else if let Some(line) = line.strip_prefix('>') {
            output.push(format!(
                "<blockquote>{}</blockquote>",
                inline_html(line.strip_prefix(' ').unwrap_or(line))
            ));
        } else if let Some(line) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            output.push(format!("• {}", inline_html(line)));
        } else {
            output.push(inline_html(line));
        }
    }
    let mut result = String::new();
    let mut blank = false;
    for line in output {
        if line.is_empty() {
            blank = !result.is_empty();
            continue;
        }
        if !result.is_empty() {
            result.push('\n');
        }
        if blank {
            result.push('\n');
        }
        blank = false;
        result.push_str(&line);
    }
    result.trim().into()
}

/// Parse inline syntax without handing arbitrary HTML or URL schemes to Telegram.
fn inline_html(text: &str) -> String {
    let mut out = String::new();
    let mut links = Vec::new();
    for event in Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH) {
        match event {
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                out.push_str(&escape_html(&text))
            }
            Event::Code(code) => out.push_str(&format!("<code>{}</code>", escape_html(&code))),
            Event::Start(Tag::Heading { .. } | Tag::Strong) => out.push_str("<b>"),
            Event::End(TagEnd::Heading(_) | TagEnd::Strong) => out.push_str("</b>"),
            Event::Start(Tag::Emphasis) => out.push_str("<i>"),
            Event::End(TagEnd::Emphasis) => out.push_str("</i>"),
            Event::Start(Tag::Strikethrough) => out.push_str("<s>"),
            Event::End(TagEnd::Strikethrough) => out.push_str("</s>"),
            Event::Start(Tag::Link { dest_url, .. }) => {
                let allowed = web_url(&dest_url);
                links.push(allowed);
                if allowed {
                    out.push_str(&format!("<a href=\"{}\">", escape_html(&dest_url)));
                }
            }
            Event::End(TagEnd::Link) if links.pop() == Some(true) => out.push_str("</a>"),
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            _ => {}
        }
    }
    out
}

fn table_row(line: &str) -> bool {
    line.starts_with('|') && line.ends_with('|') && line.len() > 2
}
fn table_divider(line: &str) -> bool {
    table_row(line) && line.bytes().all(|c| b"| :-".contains(&c))
}

fn table_cells(line: &str) -> Vec<String> {
    line.trim_matches('|')
        .split('|')
        .map(|cell| {
            Parser::new_ext(cell.trim(), Options::ENABLE_STRIKETHROUGH)
                .filter_map(|event| match event {
                    Event::Text(text)
                    | Event::Code(text)
                    | Event::Html(text)
                    | Event::InlineHtml(text) => Some(text.into_string()),
                    _ => None,
                })
                .collect::<String>()
        })
        .collect()
}

fn format_table(rows: &[Vec<String>]) -> String {
    let mut widths = Vec::new();
    for row in rows {
        if row.len() > widths.len() {
            widths.resize(row.len(), 0);
        }
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.width());
        }
    }
    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        lines.push(
            row.iter()
                .zip(&widths)
                .map(|(cell, width)| format!("{cell}{}", " ".repeat(width - cell.width())))
                .collect::<Vec<_>>()
                .join("  "),
        );
        if index == 0 {
            lines.push(
                widths
                    .iter()
                    .map(|width| "-".repeat(*width))
                    .collect::<Vec<_>>()
                    .join("  "),
            );
        }
    }
    lines.join("\n")
}
