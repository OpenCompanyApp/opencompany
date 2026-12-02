//! Requests, responses and the extracted page shape.
//!
//! These are the value objects of the PHP runtime, with one contract carried
//! over exactly: their serialization. A response serializes to the keys of the
//! PHP `toArray()` method in the same order, because that object is what the
//! agent tools pretty-print and what the cache stores. Requests deserialize
//! from the camelCase property names the PHP tools used, and their
//! `cache_payload()` produces the camelCase keys whose PHP `json_encode` bytes
//! are hashed into cache keys and usage records.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::php_compat::{rtrim, strings::string_cast, trim, url::parse_url_host};

/// A JSON object that keeps insertion order: the shape of every
/// `array<string, mixed>` the PHP runtime passed around.
pub type JsonMap = Map<String, Value>;

/// An ordered `array<string, string>`: section id to section text.
pub type SectionMap = IndexMap<String, String>;

/// What a provider can do. `Crawl` is listed in the catalog for Tavily and
/// Firecrawl; no adapter implements it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WebCapability {
    /// Web search.
    Search,
    /// Fetch and extract one URL.
    Fetch,
    /// Multi-page crawling (catalogued, not implemented).
    Crawl,
}

impl WebCapability {
    /// The catalog spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            WebCapability::Search => "search",
            WebCapability::Fetch => "fetch",
            WebCapability::Crawl => "crawl",
        }
    }
}

/// Normalizes a provider name the way every PHP entry point did:
/// `str_replace('-', '_', strtolower(trim($name)))`.
pub(crate) fn normalize_provider(name: &str) -> String {
    trim(name).to_ascii_lowercase().replace('-', "_")
}

/// PHP `nullable()`: trimmed, and `None` when blank.
fn nullable(value: Option<&str>) -> Option<String> {
    value
        .map(trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// Domain-list normalization shared by the search request and the policy:
/// lowercased, trimmed, without an `http(s)://` prefix, up to the first slash,
/// blanks dropped, first spelling kept.
pub(crate) fn normalize_domains(domains: &[String]) -> Vec<String> {
    let mut seen = Vec::new();
    for domain in domains {
        let domain = trim(domain).to_ascii_lowercase();
        let domain = domain
            .strip_prefix("https://")
            .or_else(|| domain.strip_prefix("http://"))
            .unwrap_or(&domain);
        let domain = trim(domain.split('/').next().unwrap_or_default());
        if !domain.is_empty() && !seen.iter().any(|seen| seen == domain) {
            seen.push(domain.to_owned());
        }
    }
    seen
}

/// An ordered JSON object from `(key, value)` pairs.
pub(crate) fn object(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}

/// A normalized search query with its routing and shaping options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WebSearchRequest {
    /// The query text.
    pub query: String,
    /// A provider override; normalized like provider names everywhere.
    pub provider: Option<String>,
    /// Maximum results, clamped to `1..=20`.
    pub max_results: i64,
    /// Only these domains may appear in results (and are sent where supported).
    pub allowed_domains: Vec<String>,
    /// These domains never appear in results.
    pub blocked_domains: Vec<String>,
    /// `basic` or `advanced`.
    pub search_depth: String,
    /// Keep result snippets.
    pub include_snippets: bool,
    /// Ask for a synthesized answer where the provider supports one.
    pub include_answer: bool,
    /// A provider-specific depth hint: `auto`, `fast`, `deep`, `basic` or `advanced`.
    pub mode: Option<String>,
    /// An optional country hint.
    pub country: Option<String>,
    /// An optional language hint.
    pub language: Option<String>,
    /// An optional recency hint.
    pub recency: Option<String>,
    /// A per-request timeout in seconds, clamped to `1..=120`.
    pub timeout_seconds: Option<i64>,
    /// Maximum answer characters, clamped to `1000..=200000`.
    pub output_limit_chars: i64,
    /// Bypass the result cache.
    pub no_cache: bool,
    /// The workspace on whose behalf the search runs; keys the cache and the usage record.
    pub workspace_id: Option<String>,
    /// The agent requesting the search.
    pub agent_id: Option<String>,
    /// The human the search runs for.
    pub user_id: Option<String>,
}

impl Default for WebSearchRequest {
    fn default() -> Self {
        WebSearchRequest {
            query: String::new(),
            provider: None,
            max_results: 8,
            allowed_domains: Vec::new(),
            blocked_domains: Vec::new(),
            search_depth: "basic".to_owned(),
            include_snippets: true,
            include_answer: false,
            mode: None,
            country: None,
            language: None,
            recency: None,
            timeout_seconds: None,
            output_limit_chars: 60_000,
            no_cache: false,
            workspace_id: None,
            agent_id: None,
            user_id: None,
        }
    }
}

impl WebSearchRequest {
    /// A search for `query` with every option at its default.
    pub fn new(query: impl Into<String>) -> Self {
        WebSearchRequest {
            query: query.into(),
            ..WebSearchRequest::default()
        }
    }

    /// PHP `normalized()`: trimmed, validated and clamped. Every manager
    /// normalizes before it routes, so unknown enumerations fall back to their
    /// defaults rather than failing.
    #[must_use]
    pub fn normalized(&self) -> Self {
        WebSearchRequest {
            query: trim(&self.query).to_owned(),
            provider: self.provider.as_deref().map(normalize_provider),
            max_results: self.max_results.clamp(1, 20),
            allowed_domains: normalize_domains(&self.allowed_domains),
            blocked_domains: normalize_domains(&self.blocked_domains),
            search_depth: if matches!(self.search_depth.as_str(), "basic" | "advanced") {
                self.search_depth.clone()
            } else {
                "basic".to_owned()
            },
            include_snippets: self.include_snippets,
            include_answer: self.include_answer,
            mode: self
                .mode
                .as_deref()
                .filter(|mode| matches!(*mode, "auto" | "fast" | "deep" | "basic" | "advanced"))
                .map(str::to_owned),
            country: nullable(self.country.as_deref()),
            language: nullable(self.language.as_deref()),
            recency: nullable(self.recency.as_deref()),
            timeout_seconds: self.timeout_seconds.map(|seconds| seconds.clamp(1, 120)),
            output_limit_chars: self.output_limit_chars.clamp(1_000, 200_000),
            no_cache: self.no_cache,
            workspace_id: self.workspace_id.clone(),
            agent_id: self.agent_id.clone(),
            user_id: self.user_id.clone(),
        }
    }

    /// The fields a cached search is keyed on, in the PHP order. Callers hash
    /// its PHP `json_encode` bytes.
    #[must_use]
    pub fn cache_payload(&self) -> Value {
        let domains =
            |list: &[String]| Value::Array(list.iter().map(|d| Value::String(d.clone())).collect());
        object(vec![
            ("query", Value::String(self.query.clone())),
            ("provider", opt(&self.provider)),
            ("maxResults", self.max_results.into()),
            ("allowedDomains", domains(&self.allowed_domains)),
            ("blockedDomains", domains(&self.blocked_domains)),
            ("searchDepth", Value::String(self.search_depth.clone())),
            ("includeSnippets", self.include_snippets.into()),
            ("includeAnswer", self.include_answer.into()),
            ("mode", opt(&self.mode)),
            ("country", opt(&self.country)),
            ("language", opt(&self.language)),
            ("recency", opt(&self.recency)),
            (
                "timeoutSeconds",
                self.timeout_seconds.map(Value::from).unwrap_or(Value::Null),
            ),
            ("outputLimitChars", self.output_limit_chars.into()),
        ])
    }
}

fn opt(value: &Option<String>) -> Value {
    value.clone().map_or(Value::Null, Value::String)
}

/// A normalized search result from any provider.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct WebSearchResult {
    /// The result title.
    pub title: String,
    /// The result URL.
    pub url: String,
    /// A short extract, empty when snippets were not requested.
    pub snippet: String,
    /// The provider's relevance score, when it reported one.
    pub score: Option<f64>,
    /// The publication date as the provider spelled it.
    pub published_at: Option<String>,
    /// The URL's host.
    pub source: Option<String>,
    /// Full page text, when a provider returned it.
    pub content: Option<String>,
    /// Provider-specific extras.
    pub metadata: JsonMap,
}

impl WebSearchResult {
    /// The PHP `toArray()` shape.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut result = serde_json::to_value(self).unwrap_or(Value::Null);
        empty_map_to_php_array(&mut result, "metadata");
        result
    }
}

/// A provider's answer to a search.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct WebSearchResponse {
    /// The provider that produced this response.
    pub provider: String,
    /// The normalized query.
    pub query: String,
    /// A synthesized answer, when one was requested and produced.
    pub answer: Option<String>,
    /// The normalized results.
    pub results: Vec<WebSearchResult>,
    /// Provider-specific response metadata.
    pub metadata: JsonMap,
    /// `true` when the response came from the result cache.
    pub cache_hit: bool,
}

impl WebSearchResponse {
    /// A response from `provider` for `query`.
    pub fn new(
        provider: impl Into<String>,
        query: impl Into<String>,
        results: Vec<WebSearchResult>,
    ) -> Self {
        WebSearchResponse {
            provider: provider.into(),
            query: query.into(),
            results,
            ..WebSearchResponse::default()
        }
    }

    /// A copy marked as a cache hit or miss.
    #[must_use]
    pub fn with_cache_hit(&self, cache_hit: bool) -> Self {
        WebSearchResponse {
            cache_hit,
            ..self.clone()
        }
    }

    /// The PHP `toArray()` shape, which is also the storage shape.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut result = serde_json::to_value(self).unwrap_or(Value::Null);
        empty_map_to_php_array(&mut result, "metadata");
        if let Some(results) = result.get_mut("results").and_then(Value::as_array_mut) {
            for result in results {
                empty_map_to_php_array(result, "metadata");
            }
        }
        result
    }
}

/// One heading of a page outline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct OutlineEntry {
    /// The section id: a slug of the heading, unique within the page.
    pub id: String,
    /// The heading text.
    pub title: String,
    /// The heading level, 1 to 6.
    pub level: u8,
}

/// A page after extraction: what the direct fetch and the reader providers
/// hand to the manager.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ExtractedPage {
    /// The page title, when one was found.
    pub title: Option<String>,
    /// Page metadata (`<meta>` values and the canonical URL for HTML).
    pub metadata: JsonMap,
    /// The headings in document order.
    pub outline: Vec<OutlineEntry>,
    /// Section id (or `full`) to the section's Markdown, heading included.
    pub sections: SectionMap,
    /// The whole page as Markdown.
    pub full_content: String,
}

/// A provider's answer to a fetch: one page, extracted.
///
/// Serialization is the PHP `toArray()` shape plus `raw_html`, which the
/// `html` format returns to the agent and which therefore survives the cache.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct WebFetchResponse {
    /// The provider that produced this response.
    pub provider: String,
    /// The requested URL.
    pub url: String,
    /// The URL after redirects, when the provider reported one.
    pub final_url: Option<String>,
    /// The HTTP status of the page, when known.
    pub status_code: Option<u16>,
    /// The page's content type.
    pub content_type: Option<String>,
    /// The format the content was requested in.
    pub format: String,
    /// The page title.
    pub title: Option<String>,
    /// Page metadata.
    pub metadata: JsonMap,
    /// The headings in document order.
    pub outline: Vec<OutlineEntry>,
    /// Section id (or `full`) to the section's text.
    pub sections: SectionMap,
    /// The page content, possibly sliced by the tool layer.
    pub content: String,
    /// The unsliced HTML, for the `html` format.
    pub raw_html: Option<String>,
    /// `true` when `content` is a slice of a longer text.
    pub truncated: bool,
    /// The token that continues a truncated `content`.
    pub next_chunk_token: Option<String>,
    /// How the content was produced (`html_dom`, `jina_reader`, ...).
    pub extraction_method: Option<String>,
    /// Fetch diagnostics (`bytes`, the request `headers`, provider payloads).
    pub meta: JsonMap,
    /// `true` when the response came from the result cache.
    pub cache_hit: bool,
}

impl WebFetchResponse {
    /// A response from `provider` for `url` with `content`.
    pub fn new(
        provider: impl Into<String>,
        url: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        WebFetchResponse {
            provider: provider.into(),
            url: url.into(),
            content: content.into(),
            ..WebFetchResponse::default()
        }
    }

    /// PHP `withContent()`: replaces the sliced fields and merges `meta`
    /// (existing keys keep their position and take the new value).
    #[must_use]
    pub fn with_content(
        &self,
        content: impl Into<String>,
        truncated: bool,
        next_chunk_token: Option<String>,
        meta: JsonMap,
    ) -> Self {
        WebFetchResponse {
            content: content.into(),
            truncated,
            next_chunk_token,
            meta: self.meta.clone().into_iter().chain(meta).collect(),
            ..self.clone()
        }
    }

    /// A copy marked as a cache hit or miss.
    #[must_use]
    pub fn with_cache_hit(&self, cache_hit: bool) -> Self {
        WebFetchResponse {
            cache_hit,
            ..self.clone()
        }
    }

    /// The PHP `toArray()` shape: the storage shape without `raw_html`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut json = serde_json::to_value(self).unwrap_or(Value::Null);
        empty_map_to_php_array(&mut json, "metadata");
        empty_map_to_php_array(&mut json, "sections");
        empty_map_to_php_array(&mut json, "meta");
        if let Value::Object(map) = &mut json {
            map.shift_remove("raw_html");
        }
        json
    }
}

/// The text of a scalar field of a decoded provider payload, PHP `(string)`
/// semantics with a fallback: `None`, arrays and objects give `fallback`.
pub(crate) fn string_field(item: &Value, key: &str, fallback: &str) -> String {
    item.get(key)
        .and_then(string_cast)
        .unwrap_or_else(|| fallback.to_owned())
}

/// PHP `$value ?: null`: an empty string becomes `None`.
pub(crate) fn non_empty(value: String) -> Option<String> {
    if value.is_empty() || value == "0" {
        None
    } else {
        Some(value)
    }
}

/// PHP `limit()`: text longer than `limit` characters is cut (trailing
/// whitespace removed) and marked. A limit of zero or less leaves it alone.
pub(crate) fn limit(value: &str, limit: i64) -> String {
    if limit <= 0 || value.chars().count() as i64 <= limit {
        return value.to_owned();
    }
    let cut: String = value.chars().take(limit as usize).collect();
    format!("{}\n\n[truncated to {limit} characters]", rtrim(&cut))
}

/// PHP `sourceUrl()`: the lowercased host of a result URL, when there is one.
pub(crate) fn source_url(url: &str) -> Option<String> {
    parse_url_host(url).map(|host| host.to_ascii_lowercase())
}

/// The first result when PHP would treat it as an associative array or list.
pub(crate) fn first_item(data: &Value) -> Option<&Value> {
    let results = &data["results"];
    let first = results.get(0).or_else(|| results.get("0"))?;
    (first.is_object() || first.is_array()).then_some(first)
}

/// PHP encodes an empty associative array as a JSON list.
fn empty_map_to_php_array(value: &mut Value, key: &str) {
    if let Some(field) = value.get_mut(key)
        && field.as_object().is_some_and(JsonMap::is_empty)
    {
        *field = Value::Array(Vec::new());
    }
}
