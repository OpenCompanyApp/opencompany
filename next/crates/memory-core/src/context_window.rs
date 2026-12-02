//! Context windows per model, ported from `ModelContextRegistry`.
//!
//! The registry holds no table of its own. The AI catalog supplies the
//! providers, their aliases and the context window of each known model as
//! data; administrators may override windows per model, optionally scoped to
//! a provider. The lookup order is:
//!
//! 1. an exact override, scoped to the provider first, then by model;
//! 2. the catalog entry of a known provider, falling back to that provider's
//!    default window for models it does not list;
//! 3. across every catalog model and every override: the longest prefix of
//!    the model id, then the closest known id within a Levenshtein distance
//!    of five bytes;
//! 4. the configured default window.
//!
//! An unknown provider skips step 2 entirely, so a known model id with an
//! unknown provider is still matched catalog-wide in step 3.

use crate::php;

/// Maximum Levenshtein distance for a fuzzy model match.
const LEVENSHTEIN_MAX_DISTANCE: usize = 5;

/// Context window data of one model, as the AI catalog holds it.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
pub struct ModelWindow {
    /// Model id.
    pub id: String,
    /// Context window in tokens.
    pub context_window: i64,
}

/// Context window data of one provider, in catalog order.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
pub struct ProviderWindows {
    /// Canonical provider id, lower case.
    pub id: String,
    /// Other names the provider answers to.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Window of models the provider runs without listing them.
    pub default_context_window: i64,
    /// Listed models, in catalog order.
    #[serde(default)]
    pub models: Vec<ModelWindow>,
}

impl ProviderWindows {
    /// Resolves a provider name or alias to this provider, matching PHP's
    /// case-insensitive lookup after trimming whitespace.
    pub fn matches(&self, name: &str) -> bool {
        let name = name.trim().to_ascii_lowercase();
        name == self.id
            || self
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(&name))
    }

    /// The window a model resolves to inside this provider: its own when it
    /// is listed, otherwise the provider default.
    pub fn window_for(&self, model: &str) -> i64 {
        self.models
            .iter()
            .find(|entry| entry.id == model)
            .map_or(self.default_context_window, |entry| entry.context_window)
    }
}

/// Every provider the AI catalog knows, in catalog order.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
pub struct ContextCatalog {
    /// Providers, in catalog order.
    pub providers: Vec<ProviderWindows>,
}

impl ContextCatalog {
    /// Every catalog model id with its window, in catalog order, the first
    /// occurrence of an id winning.
    pub fn windows(&self) -> Vec<(&str, i64)> {
        let mut windows: Vec<(&str, i64)> = Vec::new();
        for provider in &self.providers {
            for model in &provider.models {
                if !windows.iter().any(|(id, _)| *id == model.id) {
                    windows.push((model.id.as_str(), model.context_window));
                }
            }
        }
        windows
    }

    /// The provider a name or alias denotes.
    pub fn provider(&self, name: &str) -> Option<&ProviderWindows> {
        self.providers
            .iter()
            .find(|provider| provider.matches(name))
    }
}

/// Resolves the context window of a model.
///
/// `overrides` are the administrator overrides in their stored order; keys
/// are either a model id or `provider:model`. `default_window` is
/// `memory.context_windows.default`.
pub fn context_window(
    model: &str,
    provider: Option<&str>,
    catalog: &ContextCatalog,
    overrides: &[(String, i64)],
    default_window: i64,
) -> i64 {
    // 1. Exact overrides win, scoped to the provider before model-wide.
    if let Some(provider) = provider
        && let Some(window) = override_for(overrides, &format!("{provider}:{model}"))
    {
        return window;
    }
    if let Some(window) = override_for(overrides, model) {
        return window;
    }

    // 2. A known provider decides, even for models it does not list.
    if let Some(known) = provider.and_then(|name| catalog.provider(name)) {
        return known.window_for(model);
    }

    // 3. Catalog-wide match over every catalog model, then override-only ids.
    //    An override for a catalog id replaces its window in place.
    let mut registry: Vec<(&str, i64)> = Vec::new();
    for (id, window) in catalog.windows() {
        let overridden = overrides
            .iter()
            .find(|(key, _)| key == id)
            .map_or(window, |(_, value)| *value);
        registry.push((id, overridden));
    }
    for (key, value) in overrides {
        if !registry.iter().any(|(id, _)| *id == key.as_str()) {
            registry.push((key.as_str(), *value));
        }
    }

    let mut best: Option<(usize, i64)> = None;
    for (id, window) in &registry {
        if model.starts_with(id) && best.is_none_or(|(length, _)| id.len() > length) {
            best = Some((id.len(), *window));
        }
    }
    if let Some((_, window)) = best {
        return window;
    }

    let mut closest: Option<(usize, i64)> = None;
    for (id, window) in &registry {
        let distance = php::levenshtein(model, id);
        if closest.is_none_or(|(best_distance, _)| distance < best_distance) {
            closest = Some((distance, *window));
        }
    }
    if let Some((distance, window)) = closest
        && distance <= LEVENSHTEIN_MAX_DISTANCE
    {
        return window;
    }

    // 4. Conservative default.
    default_window
}

fn override_for(overrides: &[(String, i64)], key: &str) -> Option<i64> {
    overrides
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, window)| *window)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> ContextCatalog {
        ContextCatalog {
            providers: vec![
                ProviderWindows {
                    id: "north".into(),
                    aliases: vec!["NORTH".into()],
                    default_context_window: 64_000,
                    models: vec![
                        ModelWindow {
                            id: "north-1".into(),
                            context_window: 128_000,
                        },
                        ModelWindow {
                            id: "north-1-mini".into(),
                            context_window: 64_000,
                        },
                    ],
                },
                ProviderWindows {
                    id: "south".into(),
                    aliases: vec![],
                    default_context_window: 32_000,
                    models: vec![ModelWindow {
                        id: "small".into(),
                        context_window: 8_000,
                    }],
                },
            ],
        }
    }

    #[test]
    fn known_providers_decide_for_unlisted_models() {
        let empty: Vec<(String, i64)> = Vec::new();
        assert_eq!(
            context_window("north-1", Some("NORTH"), &catalog(), &empty, 32_000),
            128_000
        );
        // No prefix matching inside a provider.
        assert_eq!(
            context_window("north-1-preview", Some("north"), &catalog(), &empty, 32_000),
            64_000
        );
        assert_eq!(
            context_window("north-1-preview", Some("ghost"), &catalog(), &empty, 32_000),
            128_000
        );
    }

    #[test]
    fn overrides_win_in_scoped_order() {
        let overrides = vec![("north-1".to_owned(), 1), ("north:north-1".to_owned(), 2)];
        assert_eq!(
            context_window("north-1", Some("north"), &catalog(), &overrides, 32_000),
            2
        );
        assert_eq!(
            context_window("north-1", None, &catalog(), &overrides, 32_000),
            1
        );
    }

    #[test]
    fn fuzzy_matches_need_five_edits_at_most() {
        let empty: Vec<(String, i64)> = Vec::new();
        assert_eq!(
            context_window("north-l", None, &catalog(), &empty, 32_000),
            128_000
        );
        assert_eq!(
            context_window("zzzzzzzzzzzz", None, &catalog(), &empty, 32_000),
            32_000
        );
    }
}
