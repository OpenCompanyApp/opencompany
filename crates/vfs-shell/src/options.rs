//! Shared GNU-style argument scanner driven by the VFS command registry.
//!
//! Custom grammars (including find expressions and xargs) use their own
//! parsers. Quoting has already been resolved by the shell lexer.

use crate::{CommandSpec, ShellError};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// Parsed options and the exact operand masks needed for virtual path expansion.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options<'a> {
    /// Recognized flags in canonical spelling, including any leading dashes.
    pub flags: BTreeSet<&'a str>,
    /// Each option's occurrences with values in input order.
    pub values: BTreeMap<&'a str, Vec<&'a str>>,
    /// Operands are never interpreted again as options.
    pub operands: Vec<&'a str>,
    /// First-character quote mask aligned with operands.
    pub operand_literal: Vec<bool>,
    /// Unquoted glob metacharacter mask aligned with operands.
    pub operand_glob: Vec<bool>,
    /// Size obtained from shorthand such as head -4c.
    pub numeric: Option<&'a str>,
}

impl Options<'_> {
    /// Query the canonical spelling (e.g. "-n" or "--hidden").
    pub fn has(&self, flag: &str) -> bool {
        self.flags.contains(flag)
    }

    /// The last value supplied for the canonical option.
    pub fn value(&self, key: &str) -> Option<&str> {
        self.values.get(key)?.last().copied()
    }
}

/// Parse options with attached values, aliases, clusters and a "--" delimiter.
///
/// Quote-mask entries not supplied by the caller default to unquoted.
pub fn parse_options<'a>(
    name: &str,
    spec: &'a CommandSpec,
    words: &'a [String],
    literal: &[bool],
    glob: &[bool],
) -> Result<Options<'a>, ShellError> {
    let mut options = Options::default();
    let mut options_done = false;
    let mut pending = words.iter().enumerate();
    while let Some((index, word)) = pending.next() {
        let is_literal = literal.get(index).copied().unwrap_or(false);
        if options_done || is_literal || word == "-" || !word.starts_with('-') {
            options.operands.push(word);
            options.operand_literal.push(is_literal);
            options
                .operand_glob
                .push(glob.get(index).copied().unwrap_or(false));
            continue;
        }
        if word == "--" {
            options_done = true;
            continue;
        }

        let (key, inline) = if word.starts_with("--") {
            word.split_once('=')
                .map_or((word.as_str(), None), |(key, value)| (key, Some(value)))
        } else {
            (word.as_str(), None)
        };
        let alias = spec
            .long_aliases
            .get(key)
            .and_then(serde_json::Value::as_str);
        let canonical = alias.unwrap_or(key);
        if alias.is_some() && inline.is_none() && contains(&spec.short_flags, canonical) {
            options.flags.insert(canonical);
            continue;
        }
        if contains(&spec.value_options, canonical) && (alias.is_some() || !short_value(canonical))
        {
            let value = inline
                .or_else(|| pending.next().map(|(_, arg)| arg.as_str()))
                .ok_or_else(|| missing_value(name, canonical))?;
            options.values.entry(canonical).or_default().push(value);
            continue;
        }
        if inline.is_none() && contains(&spec.long_flags, canonical) {
            options.flags.insert(canonical);
            continue;
        }
        if spec.numeric_shorthand
            && let Some(numeric) = numeric_shorthand(word)
        {
            options.numeric = Some(numeric);
            continue;
        }
        if word.starts_with("--") || inline.is_some() {
            return Err(unsupported_flag(name, spec, word));
        }
        // The first short value option consumes the cluster's remaining text.
        for (start, letter) in word.char_indices().skip(1) {
            let spelling = format!("-{letter}");
            if let Some(key) = spec
                .value_options
                .iter()
                .find(|key| **key == spelling && short_value(key))
            {
                let attached = &word[start + letter.len_utf8()..];
                let value = if attached.is_empty() {
                    pending
                        .next()
                        .map(|(_, next)| next.as_str())
                        .ok_or_else(|| missing_value(name, key))?
                } else {
                    attached
                };
                options.values.entry(key).or_default().push(value);
                break;
            }
            if let Some(flag) = spec.short_flags.iter().find(|key| **key == spelling) {
                options.flags.insert(flag);
            } else {
                return Err(unsupported_flag(name, spec, &spelling));
            }
        }
    }
    Ok(options)
}

fn numeric_shorthand(word: &str) -> Option<&str> {
    let value = word.strip_prefix('-')?;
    let digits = value.bytes().take_while(u8::is_ascii_digit).count();
    let suffix = &value[digits..];
    (digits > 0
        && (suffix.is_empty() || suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_alphabetic()))
    .then_some(value)
}

fn short_value(spelling: &str) -> bool {
    matches!(spelling.as_bytes(), [b'-', letter] if letter.is_ascii_alphanumeric())
}

fn contains(options: &[String], name: &str) -> bool {
    options.iter().any(|option| option == name)
}

fn missing_value(name: &str, option: &str) -> ShellError {
    ShellError::new(
        "invalid_request",
        format!("{name} {option} requires a value."),
        json!({ "command": name, "option": option }),
    )
}

fn unsupported_flag(name: &str, spec: &CommandSpec, flag: &str) -> ShellError {
    ShellError::new(
        "unsupported",
        format!("Unsupported {name} flag: {flag}"),
        json!({
            "command": name,
            "flag": flag,
            "supported_flags": spec.supported_flags(),
            "hint": format!("Run `help {name}` for the supported flags and their VFS semantics."),
        }),
    )
}
