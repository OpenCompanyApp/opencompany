//! Stable and volatile system prompt frames, ported from `PromptFrameBuilder`.
//!
//! An agent's system prompt is a list of labelled sections. Sections whose
//! label is volatile (the current time, the channel, the task) change between
//! runs; keeping them out of the stable frame lets providers cache the stable
//! part. Labels are the contract: a new runtime-only section is added to the
//! volatile labels, never inferred from its text.
//!
//! The character counts of each section let cost accounting split the
//! prompt's measured tokens proportionally.

use serde::{Deserialize, Serialize};

/// The labels `PromptFrameBuilder` treats as volatile when no others are given.
pub const DEFAULT_VOLATILE_SECTION_LABELS: [&str; 3] =
    ["Current Time", "Current Context", "Current Task"];

/// One labelled part of a system prompt.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Section {
    /// Section label, matched exactly against the volatile labels.
    pub label: String,
    /// Section text, concatenated as is.
    pub content: String,
}

/// A section reduced to its label and character count.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SectionBreakdown {
    /// Section label.
    pub label: String,
    /// Characters in the section content.
    pub chars: usize,
}

/// The frames a list of sections splits into.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PromptFrame {
    /// Concatenated stable sections.
    pub stable_prompt: String,
    /// Concatenated volatile sections.
    pub volatile_prompt: String,
    /// Concatenated sections in their original order.
    pub full_prompt: String,
    /// Stable sections in their original order.
    pub stable_sections: Vec<Section>,
    /// Volatile sections in their original order.
    pub volatile_sections: Vec<Section>,
    /// Label and character count per stable section.
    pub stable_breakdown: Vec<SectionBreakdown>,
    /// Label and character count per volatile section.
    pub volatile_breakdown: Vec<SectionBreakdown>,
    /// Label and character count per section, in the original order.
    pub full_breakdown: Vec<SectionBreakdown>,
}

impl PromptFrame {
    /// The system prompts sent to the provider: the trimmed stable frame
    /// followed by the trimmed volatile frame, each only when non-empty.
    pub fn system_prompts(&self) -> Vec<String> {
        [&self.stable_prompt, &self.volatile_prompt]
            .iter()
            .map(|prompt| crate::php::trim(prompt).to_owned())
            .filter(|prompt| !prompt.is_empty())
            .collect()
    }
}

/// Splits sections into a stable and a volatile frame.
///
/// `volatile_labels` of `None` uses [`DEFAULT_VOLATILE_SECTION_LABELS`]; an
/// empty list makes every section stable. The runtime supplies authorized,
/// already formatted sections in its chosen order. Budget thresholds are
/// computed separately with [`crate::budget::snapshot`].
pub fn split_sections(sections: &[Section], volatile_labels: Option<&[String]>) -> PromptFrame {
    let is_volatile = |section: &&Section| match volatile_labels {
        Some(labels) => labels.contains(&section.label),
        None => DEFAULT_VOLATILE_SECTION_LABELS.contains(&section.label.as_str()),
    };
    let (volatile, stable): (Vec<_>, Vec<_>) = sections.iter().partition(is_volatile);
    PromptFrame {
        stable_prompt: join(stable.iter().copied()),
        volatile_prompt: join(volatile.iter().copied()),
        full_prompt: join(sections.iter()),
        stable_breakdown: breakdown(stable.iter().copied()),
        volatile_breakdown: breakdown(volatile.iter().copied()),
        full_breakdown: breakdown(sections.iter()),
        stable_sections: stable.into_iter().cloned().collect(),
        volatile_sections: volatile.into_iter().cloned().collect(),
    }
}

/// Concatenates the caller's formatted sections without adding delimiters.
fn join<'a>(sections: impl Iterator<Item = &'a Section>) -> String {
    sections.map(|section| section.content.as_str()).collect()
}

/// Keeps the input order for proportional token accounting.
fn breakdown<'a>(sections: impl Iterator<Item = &'a Section>) -> Vec<SectionBreakdown> {
    sections
        .map(|section| SectionBreakdown {
            label: section.label.clone(),
            chars: section.content.chars().count(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(label: &str, content: &str) -> Section {
        Section {
            label: label.to_owned(),
            content: content.to_owned(),
        }
    }

    #[test]
    fn runtime_sections_are_volatile_by_label() {
        let sections = [
            section("Header", "You are Riv.\n\n"),
            section("Current Time", "Time\n"),
            section("Apps", "Apps\n"),
            section("Current Task", "Task\n"),
        ];
        let frame = split_sections(&sections, None);
        assert_eq!(frame.stable_prompt, "You are Riv.\n\nApps\n");
        assert_eq!(frame.volatile_prompt, "Time\nTask\n");
        assert_eq!(frame.full_prompt, "You are Riv.\n\nTime\nApps\nTask\n");
        assert_eq!(frame.stable_breakdown[1].chars, 5);
        assert_eq!(
            frame.system_prompts(),
            ["You are Riv.\n\nApps", "Time\nTask"]
        );
    }

    #[test]
    fn custom_labels_replace_the_defaults() {
        let sections = [
            section("Current Time", "now"),
            section("Channel State", "dm"),
        ];
        let frame = split_sections(&sections, Some(&["Channel State".to_owned()]));
        assert_eq!(frame.stable_prompt, "now");
        assert_eq!(frame.volatile_prompt, "dm");
        assert_eq!(split_sections(&sections, Some(&[])).volatile_prompt, "");
    }
}
