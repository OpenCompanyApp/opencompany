//! Provider-neutral formatting and cards. Values are display data. Apps supply
//! redacted approval summaries and opaque action IDs after checking permissions.

use serde::{Deserialize, Serialize};

/// A semantic rich-text document with explicit block boundaries.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichText(pub Vec<Block>);

/// Common block structure with a plain-text representation on every channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Block {
    Paragraph(Vec<Span>),
    Heading(Vec<Span>),
    Quote(Vec<Span>),
    Bullet(Vec<Span>),
    Code(String),
}

/// Non-overlapping inline spans. Renderers escape all text in the target dialect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Span {
    Text(String),
    Bold(String),
    Italic(String),
    Strike(String),
    Code(String),
    Link { label: String, url: String },
}

impl Span {
    pub fn label(&self) -> &str {
        match self {
            Self::Text(text)
            | Self::Bold(text)
            | Self::Italic(text)
            | Self::Strike(text)
            | Self::Code(text) => text,
            Self::Link { label, .. } => label,
        }
    }
}

impl RichText {
    pub fn text(text: impl Into<String>) -> Self {
        Self(vec![Block::Paragraph(vec![Span::Text(text.into())])])
    }

    /// Convert to a readable fallback, retaining link destinations for plain clients.
    pub fn plain(&self) -> String {
        self.0
            .iter()
            .map(|block| {
                let (prefix, spans) = match block {
                    Block::Paragraph(spans) | Block::Heading(spans) => ("", spans),
                    Block::Quote(spans) => ("> ", spans),
                    Block::Bullet(spans) => ("• ", spans),
                    Block::Code(code) => return code.clone(),
                };
                let mut line = String::from(prefix);
                for span in spans {
                    line.push_str(span.label());
                    if let Span::Link { url, .. } = span {
                        line.push_str(" (");
                        line.push_str(url);
                        line.push(')');
                    }
                }
                line
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// A chat message or a structured card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Content {
    Text(RichText),
    Card(Card),
}

/// A button resolves to an opaque app-side interaction or opens a web link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ButtonAction {
    Callback(String),
    Link(String),
}

/// User-facing label and action. The receiver must authorize callbacks afresh.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Button {
    pub label: String,
    pub action: ButtonAction,
}

/// Card metadata for provider renderers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CardKind {
    /// Title states what will happen. The remaining fields describe why and where.
    Approval {
        reason: String,
        source: String,
        expires_in: Option<String>,
    },
    Task,
    Record,
}

/// Portable card with ordered fields and button rows. Fallback URL lets users
/// open the same item on platforms without native actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub kind: CardKind,
    pub title: String,
    pub fields: Vec<(String, String)>,
    pub body: RichText,
    pub buttons: Vec<Vec<Button>>,
    pub fallback_url: Option<String>,
}

impl Card {
    /// Common semantic card body. Buttonless adapters should include the fallback.
    pub fn fallback(&self) -> RichText {
        let mut blocks = Vec::new();
        if matches!(self.kind, CardKind::Approval { .. }) {
            blocks.push(Block::Heading(vec![Span::Text("Approval needed".into())]));
            blocks.push(Block::Paragraph(Vec::new()));
        }
        blocks.push(Block::Heading(vec![Span::Text(self.title.clone())]));
        blocks.extend(
            self.fields.iter().map(|(label, value)| {
                Block::Paragraph(vec![Span::Text(format!("{label}: {value}"))])
            }),
        );
        if let CardKind::Approval {
            reason,
            source,
            expires_in,
        } = &self.kind
        {
            blocks.push(Block::Paragraph(vec![Span::Text(format!(
                "From: {source}"
            ))]));
            blocks.push(Block::Paragraph(vec![Span::Text(format!("Why: {reason}"))]));
            if let Some(expiry) = expires_in {
                blocks.push(Block::Paragraph(vec![Span::Text(format!(
                    "Button expiry: {expiry}"
                ))]));
            }
        }
        if !self.body.0.is_empty() {
            blocks.push(Block::Paragraph(Vec::new()));
            blocks.extend(self.body.0.clone());
        }
        if let Some(url) = &self.fallback_url {
            blocks.push(Block::Paragraph(vec![Span::Link {
                label: "Open in OpenCompany".into(),
                url: url.clone(),
            }]));
        }
        RichText(blocks)
    }
}
