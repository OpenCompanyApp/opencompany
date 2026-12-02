//! Section extraction and plain-text conversion for Markdown-like reader output.

use std::{collections::HashMap, sync::LazyLock};

use regex::Regex;

use crate::{
    php_compat::{
        collapse_blank_lines, entities::html_entity_decode, is_space, strings::unique_slug,
        strip_spaces_before_newlines, strip_tags::strip_tags, trim, url,
    },
    value_objects::{ExtractedPage, JsonMap, OutlineEntry, SectionMap},
};

/// PHP scans heading lines without interpreting Markdown nesting or code fences.
#[derive(Debug, Clone, Copy, Default)]
pub struct MarkdownPageExtractor;

impl MarkdownPageExtractor {
    /// Split text into heading sections and preserve the original order and context.
    #[must_use]
    pub fn extract(&self, content: &str, title: Option<&str>, metadata: &JsonMap) -> ExtractedPage {
        let normalized = normalize_whitespace(content);
        let content = trim(&normalized);
        let mut outline = Vec::new();
        let mut sections = SectionMap::new();
        let mut current = "full".to_owned();
        let mut buffer = Vec::new();
        let mut seen = HashMap::new();

        static HEADING: LazyLock<Option<Regex>> = LazyLock::new(|| {
            Regex::new(r"^(#{1,6})[\x09-\x0D ]+(.+?)[\x09-\x0D ]*#*[\x09-\x0D ]*$").ok()
        });
        for line in split_lines(content) {
            if let Some((_, [hashes, title])) = HEADING
                .as_ref()
                .and_then(|regex| regex.captures(line))
                .map(|matches| matches.extract())
            {
                if !buffer.is_empty() {
                    sections.insert(current, trim(&buffer.join("\n")).to_owned());
                    buffer.clear();
                }
                let title = trim(title);
                current = unique_slug(title, &mut seen);
                outline.push(OutlineEntry {
                    id: current.clone(),
                    title: title.to_owned(),
                    level: hashes.len() as u8,
                });
            }
            buffer.push(line);
        }
        sections.insert(current, trim(&buffer.join("\n")).to_owned());
        ExtractedPage {
            title: title.map(str::to_owned),
            metadata: metadata.clone(),
            outline,
            sections,
            full_content: content.to_owned(),
        }
    }

    /// Retain the text in fences, links and images, then strip remaining HTML.
    #[must_use]
    pub fn markdown_to_plain_text(&self, content: &str) -> String {
        // Ordering and ASCII whitespace match the PHP substitutions.
        const RULES: [(&str, &str); 6] = [
            (r"(?s)```[^\n]*\n(.*?)```", "${1}\n"),
            (r"`([^`]+)`", "$1"),
            (r"!\[([^\]]*)\]\(([^)]+)\)", "$1"),
            (r"\[([^\]]+)\]\(([^)]+)\)", "$1"),
            (r"(?m)^(#{1,6})[\x09-\x0D ]*", ""),
            (r"(?m)^[\x09-\x0D ]*>[\x09-\x0D ]?", ""),
        ];
        static PATTERNS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
            RULES
                .into_iter()
                .filter_map(|(pattern, replacement)| Some((Regex::new(pattern).ok()?, replacement)))
                .collect()
        });
        let content = content.replace("\r\n", "\n").replace('\r', "\n");
        let text = PATTERNS
            .iter()
            .fold(content, |content, (regex, replacement)| {
                regex.replace_all(&content, *replacement).into_owned()
            });
        trim(&normalize_whitespace(&html_entity_decode(&strip_tags(
            &text,
        ))))
        .to_owned()
    }
}

/// Remove whitespace at line ends and cap blank-line runs.
fn normalize_whitespace(content: &str) -> String {
    collapse_blank_lines(&strip_spaces_before_newlines(content))
}

/// Split CR, LF and CRLF, including the empty final segment.
pub(crate) fn split_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n')
        .flat_map(|line| line.strip_suffix('\r').unwrap_or(line).split('\r'))
}

/// PHP counts only nonempty and nonzero words from its whitespace split.
pub(crate) fn word_count(text: &str) -> usize {
    trim(text)
        .split(|c: char| c.is_ascii() && is_space(c as u8))
        .filter(|word| !word.is_empty() && *word != "0")
        .count()
}

/// Return the object captured inside the first matching JSON fence.
pub(crate) fn fenced_json(text: &str) -> Option<&str> {
    static FENCE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r"(?is)```(?:json)?[\x09-\x0D ]*(\{.*\})[\x09-\x0D ]*```").ok()
    });
    let capture = FENCE.as_ref()?.captures(text)?.get(1)?;
    Some(trim(capture.as_str()))
}

/// Match the PHP URL check used when parsing LLM-supplied result links.
pub(crate) fn valid_url(text: &str) -> bool {
    url::filter_validate_url(text)
}
