//! Request for a single fetch, including tool-layer content selection.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{php_compat::trim, value_objects::normalize_provider};

/// Normalized routing, extraction and display options for a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WebFetchRequest {
    /// Target URL.
    pub url: String,
    /// Explicit provider override.
    pub provider: Option<String>,
    /// Tool content selection mode.
    pub mode: String,
    /// Requested output format.
    pub format: String,
    /// Maximum display characters per chunk.
    pub max_chars: i64,
    /// Reserved summarization option.
    pub summarize: bool,
    /// Optional focus note.
    pub prompt: Option<String>,
    /// Target section heading.
    pub heading: Option<String>,
    /// Target section identifier.
    pub section_id: Option<String>,
    /// Phrase to locate in the page.
    pub r#match: Option<String>,
    /// Reserved start boundary.
    pub start_after: Option<String>,
    /// Reserved end boundary.
    pub end_before: Option<String>,
    /// Continuation of a previous chunk.
    pub chunk_token: Option<String>,
    /// Timeout in seconds.
    pub timeout_seconds: Option<i64>,
    /// Provider routing strategy.
    pub strategy: String,
    /// Display metadata.
    pub include_metadata: bool,
    /// Display outline.
    pub include_outline: bool,
    /// Maximum provider output characters.
    pub output_limit_chars: i64,
    /// Bypass the result cache.
    pub no_cache: bool,
    /// Workspace governing this request.
    pub workspace_id: Option<String>,
    /// Agent requesting the page.
    pub agent_id: Option<String>,
    /// Human the request runs on behalf of.
    pub user_id: Option<String>,
}

impl Default for WebFetchRequest {
    fn default() -> Self {
        Self {
            url: String::new(),
            provider: None,
            mode: "main".to_owned(),
            format: "markdown".to_owned(),
            max_chars: 12_000,
            summarize: false,
            prompt: None,
            heading: None,
            section_id: None,
            r#match: None,
            start_after: None,
            end_before: None,
            chunk_token: None,
            timeout_seconds: None,
            strategy: "auto".to_owned(),
            include_metadata: true,
            include_outline: true,
            output_limit_chars: 100_000,
            no_cache: false,
            workspace_id: None,
            agent_id: None,
            user_id: None,
        }
    }
}

impl WebFetchRequest {
    /// Fetch one URL with default options.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            ..Self::default()
        }
    }

    /// Normalize enumerations, trim user text and clamp request limits.
    #[must_use]
    pub fn normalized(&self) -> Self {
        let optional = |value: &Option<String>| {
            value
                .as_deref()
                .map(trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let mode = enum_value(
            &self.mode,
            &[
                "metadata", "outline", "main", "full", "section", "match", "chunk",
            ],
            "main",
        );
        let format = enum_value(&self.format, &["markdown", "text", "html"], "markdown");
        let strategy = enum_value(
            &self.strategy,
            &["auto", "direct_only", "provider_only"],
            "auto",
        );
        Self {
            url: trim(&self.url).to_owned(),
            provider: self.provider.as_deref().map(normalize_provider),
            mode,
            format,
            strategy,
            max_chars: self.max_chars.clamp(50, 50_000),
            prompt: optional(&self.prompt),
            heading: optional(&self.heading),
            section_id: optional(&self.section_id),
            r#match: optional(&self.r#match),
            start_after: optional(&self.start_after),
            end_before: optional(&self.end_before),
            chunk_token: optional(&self.chunk_token),
            timeout_seconds: self.timeout_seconds.map(|value| value.clamp(1, 120)),
            output_limit_chars: self.output_limit_chars.clamp(1000, 200_000),
            ..self.clone()
        }
    }

    /// Cache identity excludes display modes so chunks and outlines reuse the same extracted page.
    pub fn cache_payload(&self) -> Value {
        json!({"url": self.url, "provider": self.provider, "format": self.format,
            "timeoutSeconds": self.timeout_seconds, "strategy": self.strategy,
            "outputLimitChars": self.output_limit_chars})
    }
}

/// Preserve a known enum spelling, using the PHP default for everything else.
fn enum_value(value: &str, choices: &[&str], default: &str) -> String {
    if choices.contains(&value) {
        value
    } else {
        default
    }
    .to_owned()
}
