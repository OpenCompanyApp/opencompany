//! Side-effect classification for durable shell receipts.

use crate::{RedirectMode, Stream, parse, reference};
use serde::Serialize;

/// Execution effect used when recording or replaying one VFS shell call.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    /// Shell syntax and commands declare no mutation.
    Read,
    /// The line can mutate, or syntax prevents a safe read classification.
    Write,
}

/// Classify all declarations, including unreachable branches and nested xargs.
/// Bad syntax and malformed xargs options are conservative writes. This
/// classification never substitutes for the app's per-resource policy.
pub fn classify_effect(line: &str) -> Effect {
    let (Ok(groups), Ok(registry)) = (parse(line), reference()) else {
        return Effect::Write;
    };
    for command in groups.iter().flat_map(|group| &group.pipeline) {
        if command.redirections.iter().any(|r| {
            r.stream != Stream::Stdin && r.mode != RedirectMode::Merge && r.path != "/dev/null"
        }) {
            return Effect::Write;
        }
        let mut words = command.words.as_slice();
        let mut literal = command.literal.as_slice();
        while let Some((name, args)) = words.split_first() {
            let name = name.strip_prefix("/bin/").unwrap_or(name);
            // Avok's app commands stage changes only after the same composed
            // write preflight as built-in redirections.
            if name == "render"
                || name == "sql" && crate::SqlArgs::parse(args).is_ok_and(|sql| sql.into.is_some())
            {
                return Effect::Write;
            }
            let Some((name, spec)) = registry.resolve(name) else {
                break;
            };
            if matches!(
                spec.class.as_str(),
                "write" | "destructive" | "binary-archive"
            ) || spec.writes.is_some()
            {
                return Effect::Write;
            }
            let arg_literal = &literal[1..];
            if name == "sed" && sed_writes(args, arg_literal) {
                return Effect::Write;
            }
            if name != "xargs" {
                break;
            }
            let Some(next) = inner_command(args, arg_literal) else {
                return Effect::Write;
            };
            words = &args[next..];
            literal = &arg_literal[next..];
        }
    }
    Effect::Read
}

/// Classify a built-in script for a host's composed write policy. Custom
/// command effects are gated independently by their runtime tool registry.
pub fn write_action(line: &str) -> Option<&'static str> {
    if classify_effect(line) == Effect::Read {
        return None;
    }
    Some(match (crate::parse_script(line), reference()) {
        (Ok(script), Ok(registry)) => declared_action_class(&script, registry),
        _ => "reversible_edit",
    })
}

/// The declared shell action is a floor. The host can raise it according
/// to the resource paths, and its own commands must apply their own policy.
pub(crate) fn declared_action_class(
    script: &crate::Script,
    registry: &crate::Reference,
) -> &'static str {
    let order = [
        "read",
        "reversible_edit",
        "delete",
        "structural",
        "governance",
    ];
    let mut rank = 1;
    for stage in script.pipelines.iter().flat_map(|group| &group.stages) {
        let command = stage.simple();
        let mut words = command.words.as_slice();
        let mut literal = command.literal.as_slice();
        while let Some((name, args)) = words.split_first() {
            let name = name.strip_prefix("/bin/").unwrap_or(name);
            let Some((name, spec)) = registry.resolve(name) else {
                break;
            };
            if let Some(position) = order
                .iter()
                .position(|class| Some(*class) == spec.action_class.as_deref())
            {
                rank = rank.max(position);
            }
            if name != "xargs" {
                break;
            }
            let arg_literal = &literal[1..];
            let Some(next) = inner_command(args, arg_literal) else {
                break;
            };
            words = &args[next..];
            literal = &arg_literal[next..];
        }
    }
    order[rank]
}

/// Only explicitly typed xargs words decide the invocation's effect. Values
/// added from stdin at runtime are literal operands.
pub(crate) fn inner_command(words: &[String], literal: &[bool]) -> Option<usize> {
    let mut index = 0;
    while let Some(word) = words.get(index) {
        if literal[index] || !word.starts_with('-') || word == "-" {
            return Some(index);
        }
        if word == "--" {
            return Some(index + 1);
        }
        if matches!(word.as_str(), "-I" | "-n" | "-d" | "--max-args") {
            index += 2;
            if index > words.len() {
                return None;
            }
            continue;
        }
        if matches!(word.as_str(), "-0" | "--null" | "-r" | "--no-run-if-empty")
            || word.len() > 2
                && ["-I", "-n", "-d"]
                    .iter()
                    .any(|prefix| word.starts_with(prefix))
            || word.starts_with("--max-args=")
            || word.starts_with("--delimiter=")
        {
            index += 1;
            continue;
        }
        return None;
    }
    Some(words.len())
}

fn sed_writes(words: &[String], literal: &[bool]) -> bool {
    words
        .iter()
        .zip(literal)
        .take_while(|(word, _)| word.as_str() != "--")
        .any(|(word, quoted)| {
            !quoted
                && (word == "--in-place"
                    || word.starts_with("--in-place=")
                    || word.strip_prefix('-').is_some_and(|options| {
                        options
                            .bytes()
                            .take_while(u8::is_ascii_alphabetic)
                            .any(|byte| byte == b'i')
                    }))
        })
}
