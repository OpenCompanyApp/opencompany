//! Embedded, data-driven provider/model registry and token price estimates.

use crate::Usage;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// Catalog wire protocol. Each format selects a request encoder and a streaming decoder.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub enum ApiFormat {
    #[serde(rename = "openai_compat")]
    ChatCompletions,
    #[serde(rename = "codex")]
    Responses,
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "gemini")]
    Gemini,
    #[serde(rename = "ollama")]
    Ollama,
    #[serde(rename = "cohere")]
    Cohere,
}

/// Credential contract declared by the provider catalog.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    #[default]
    ApiKey,
    Oauth,
    None,
}

/// Provider-level defaults and model overrides. This is metadata independent of workspace configuration.
#[derive(Clone, Debug, Deserialize)]
pub struct ProviderInfo {
    pub icon: Option<String>,
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub api_key_url: Option<String>,
    pub api_format: ApiFormat,
    pub auth: AuthMode,
    pub default_url: Option<String>,
    pub default_model: Option<String>,
    pub cheap_model: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub models: BTreeMap<String, ModelInfo>,
    #[serde(default = "context_window")]
    pub default_context_window: u32,
    #[serde(default = "output_tokens")]
    pub default_max_output_tokens: u32,
    #[serde(default = "yes")]
    pub supports_tools_by_default: bool,
    #[serde(default = "yes")]
    pub supports_streaming_by_default: bool,
    #[serde(default)]
    pub supports_prompt_cache_by_default: bool,
    pub supports_embeddings: Option<bool>,
    pub default_pricing: Option<Pricing>,
    #[serde(default)]
    pub cache_options: CacheOptions,
    #[serde(default)]
    pub chat_options: ChatWireOptions,
    #[serde(default)]
    pub alias_model_replacements: BTreeMap<String, Vec<(String, String)>>,
}

/// Anthropic cache options selected from catalog data.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CacheOptions {
    pub cache_control: Option<Value>,
}

/// Compatibility flags for per-endpoint extensions to Chat Completions.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ChatWireOptions {
    pub stream_usage: bool,
    pub max_completion_tokens: bool,
    pub thinking_style: ChatThinkingStyle,
    pub replay_reasoning_content: bool,
    pub replay_reasoning_details: bool,
}

/// Wire encoding for Chat Completions reasoning options.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatThinkingStyle {
    #[default]
    None,
    Typed,
    EnableThinking,
}

/// Metadata resolved for either a catalogued or a caller-supplied model ID.
#[derive(Clone, Debug, Deserialize)]
pub struct ModelInfo {
    #[serde(alias = "display_name", default)]
    pub label: String,
    #[serde(alias = "context", default = "context_window")]
    pub context_window: u32,
    #[serde(alias = "max_output", default = "output_tokens")]
    pub max_output_tokens: u32,
    pub pricing: Option<Pricing>,
    #[serde(default = "yes")]
    pub supports_tools: bool,
    #[serde(default = "yes")]
    pub supports_streaming: bool,
    #[serde(default)]
    pub supports_prompt_cache: bool,
    #[serde(alias = "thinking", default)]
    pub supports_reasoning: bool,
    #[serde(default = "known")]
    pub status: String,
}

/// Pricing per million tokens, in USD. Separate cache prices fall back to the input rate.
#[derive(Clone, Debug, Deserialize)]
pub struct Pricing {
    pub input_usd_per_million: Option<f64>,
    pub output_usd_per_million: Option<f64>,
    pub cache_read_usd_per_million: Option<f64>,
    pub cache_write_usd_per_million: Option<f64>,
    #[serde(default = "paid")]
    pub kind: String,
    pub source: Option<String>,
}

impl Pricing {
    /// Estimate USD to eight decimals with the ledger's exact PHP arithmetic
    /// (`App\Domain\Ai\Usage\CostCalculator`): each token bucket is priced per
    /// million, the four amounts are summed in order, and the total is rounded by
    /// PHP's `round()`. Free and included models cost nothing; unknown kinds and
    /// missing prices have no estimate.
    pub fn estimate(&self, usage: Usage) -> Option<f64> {
        match self.kind.as_str() {
            "free" | "included" => return Some(0.0),
            "paid" => (),
            _ => return None,
        }
        let input = self.input_usd_per_million?;
        let output = self.output_usd_per_million?;
        let uncached = usage
            .input
            .saturating_sub(usage.cache_read)
            .saturating_sub(usage.cache_write);
        // Invariant: the per-bucket divisions and the sum order are part of the
        // contract. Computing in micro-dollars first changes which side of a
        // rounding tie a total lands on, for example 3 tokens at $0.075.
        let input_cost = uncached as f64 * input / 1_000_000.0;
        let output_cost = usage.output as f64 * output / 1_000_000.0;
        let cache_read_cost = usage.cache_read as f64
            * self.cache_read_usd_per_million.unwrap_or(input)
            / 1_000_000.0;
        let cache_write_cost = usage.cache_write as f64
            * self.cache_write_usd_per_million.unwrap_or(input)
            / 1_000_000.0;
        Some(php_round(
            ((input_cost + output_cost) + cache_read_cost) + cache_write_cost,
        ))
    }
}

/// PHP's `round($value, 8)` for the non-negative ledger totals, as implemented in
/// php-src `ext/standard/math.c`: scale, truncate toward zero, repair a truncation
/// that lost an integer, then compare the value against the half point in value
/// space. A plain `(value * 1e8).round()` rounds the other way on exact ties.
fn php_round(value: f64) -> f64 {
    if !value.is_finite() || value == 0.0 {
        return value;
    }
    const EXPONENT: f64 = 100_000_000.0;
    let truncated = (value * EXPONENT).floor();
    let integral = if (truncated + 1.0) / EXPONENT == value {
        truncated + 1.0
    } else {
        truncated
    };
    // Beyond this magnitude the eight-decimal rounding is a no-op.
    if integral >= 1e16 {
        return value;
    }
    let half = (integral + 0.5) / EXPONENT;
    let rounded = if value >= half {
        integral + 1.0
    } else {
        integral
    };
    rounded / EXPONENT
}

/// Committed provider catalog. Loading performs no file I/O or network requests.
#[derive(Clone, Debug)]
pub struct Catalog(BTreeMap<String, ProviderInfo>);

impl Catalog {
    /// Decode the catalog shipped with this build.
    pub fn bundled() -> Result<Self, serde_json::Error> {
        serde_json::from_str(include_str!("../catalog/providers.json")).map(Self)
    }

    /// Iterate over canonical provider records.
    pub fn providers(&self) -> impl Iterator<Item = &ProviderInfo> {
        self.0.values()
    }

    /// Look up a canonical ID or legacy alias, case-insensitively.
    pub fn provider(&self, name: &str) -> Option<&ProviderInfo> {
        let name = name.trim().to_ascii_lowercase();
        self.0.get(&name).or_else(|| {
            self.providers().find(|provider| {
                provider
                    .aliases
                    .iter()
                    .any(|alias| alias.eq_ignore_ascii_case(&name))
            })
        })
    }

    /// Resolve the workspace's cheap-model alias for this provider. The caller
    /// supplies the setting for the canonical provider, if configured. Otherwise
    /// use the catalog's cheap choice or its provider default.
    pub fn resolve_cheap<'a>(
        &'a self,
        provider: &str,
        workspace_model: Option<&str>,
    ) -> Option<(&'a ProviderInfo, String, ModelInfo)> {
        let info = self.provider(provider)?;
        let model = workspace_model
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .or(info.cheap_model.as_deref())
            .or(info.default_model.as_deref())?;
        self.resolve(provider, model)
    }

    /// Resolve a provider and apply alias-scoped model upgrades before lookup.
    pub fn resolve<'a>(
        &'a self,
        provider: &str,
        model: &str,
    ) -> Option<(&'a ProviderInfo, String, ModelInfo)> {
        let info = self.provider(provider)?;
        let model = info.replacement_for_alias(provider, model).unwrap_or(model);
        Some((info, model.to_owned(), info.model(model)))
    }
}

impl ProviderInfo {
    /// Find a model replacement applicable to the originally stored provider alias.
    pub fn replacement_for_alias(&self, alias: &str, model: &str) -> Option<&str> {
        self.alias_model_replacements
            .get(&alias.trim().to_ascii_lowercase())?
            .iter()
            .find_map(|(prefix, replacement)| {
                model.starts_with(prefix).then_some(replacement.as_str())
            })
    }

    /// Resolve model metadata. An unlisted model inherits this provider's defaults.
    pub fn model(&self, model: &str) -> ModelInfo {
        let mut info = self
            .models
            .get(model)
            .cloned()
            .unwrap_or_else(|| ModelInfo {
                label: String::new(),
                context_window: self.default_context_window,
                max_output_tokens: self.default_max_output_tokens,
                pricing: self.default_pricing.clone(),
                supports_tools: self.supports_tools_by_default,
                supports_streaming: self.supports_streaming_by_default,
                supports_prompt_cache: self.supports_prompt_cache_by_default,
                supports_reasoning: false,
                status: "unknown".into(),
            });
        if info.label.is_empty() {
            info.label = model_label(model);
        }
        info
    }
}

fn model_label(model: &str) -> String {
    let model = model
        .rsplit_once('-')
        .filter(|(_, suffix)| suffix.len() == 8 && suffix.bytes().all(|byte| byte.is_ascii_digit()))
        .map_or(model, |(name, _)| name);
    model
        .replace('/', " / ")
        .split([' ', '-', '_'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .into_iter()
                .flat_map(char::to_uppercase)
                .chain(chars)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn context_window() -> u32 {
    32_000
}
fn output_tokens() -> u32 {
    4_096
}
fn yes() -> bool {
    true
}
fn known() -> String {
    "known".into()
}
fn paid() -> String {
    "paid".into()
}
