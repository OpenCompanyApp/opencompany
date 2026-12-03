//! Render discoverable command help from the same reference that parses argv.

use super::{Result, Segment};
use crate::{CommandSpec, Reference, ShellError, reference};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn wanted(words: &[String], literal: &[bool]) -> bool {
    words
        .iter()
        .zip(literal)
        .any(|(word, literal)| word == "--help" && !literal)
}

/// Help and discovery can describe commands whose PHP specs mark them as
/// recognized but unsupported.
pub(super) fn dispatch(
    commands: &super::CommandRegistry<'_>,
    name: &str,
    words: &[String],
    explicit_help: bool,
) -> Result<Segment> {
    let registry = reference()?;
    if explicit_help {
        let (canonical, spec) = lookup(registry, name)?;
        return help(registry, Some((canonical, spec)));
    }
    let (output, entry) = match name {
        "help" | "man" => {
            if words.len() > 1 {
                return Err(ShellError::invalid(
                    "help accepts at most one command name.",
                ));
            }
            if let Some(extra) = words.first().and_then(|word| commands.help(word)) {
                return Ok(document(extra.markdown.clone(), Value::Null));
            }
            return help(
                registry,
                words
                    .first()
                    .map(|name| lookup(registry, name))
                    .transpose()?,
            );
        }
        "which" | "command" => {
            let words = if name == "command" {
                if words.first().is_none_or(|word| word != "-v") {
                    return Err(ShellError::suggestion(
                        "Only command -v is supported by the VFS command builtin.",
                        "Use command -v NAME, which NAME, or help NAME.",
                    ));
                }
                &words[1..]
            } else {
                words
            };
            if words.is_empty() {
                return Err(ShellError::invalid(
                    "which requires at least one command name.",
                ));
            }
            let mut output = String::new();
            let mut entry = Value::Null;
            for word in words {
                if commands.help(word).is_some() {
                    output.push_str(super::registry::bin_name(word));
                    output.push('\n');
                    continue;
                }
                let (canonical, spec) = lookup(registry, word)?;
                output.push_str(canonical);
                if spec.status != "implemented" {
                    output.push_str(&format!(
                        " (recognized, not supported: {})",
                        spec.unsupported_reason.as_deref().unwrap_or_default()
                    ));
                }
                output.push('\n');
                if words.len() == 1 {
                    entry = registry.command_entry(canonical);
                }
            }
            (output, entry)
        }
        "type" => {
            let [word] = words else {
                return Err(ShellError::invalid(
                    "type requires exactly one command name.",
                ));
            };
            if commands.help(word).is_some() {
                let name = super::registry::bin_name(word);
                return Ok(document(
                    format!("{name} is a VFS command; status=implemented; class=app.\n"),
                    Value::Null,
                ));
            }
            let (canonical, spec) = lookup(registry, word)?;
            let alias = if canonical == word {
                String::new()
            } else {
                format!(" (alias of {canonical})")
            };
            let suffix = spec
                .suggestion
                .as_ref()
                .map_or_else(String::new, |text| format!(" {text}"));
            (
                format!(
                    "{word} is a VFS command{alias}; status={}; class={}.{suffix}\n",
                    spec.status, spec.class
                ),
                registry.command_entry(canonical),
            )
        }
        _ => {
            return Err(ShellError::unsupported(
                "Unsupported command discovery operation.",
            ));
        }
    };
    Ok(document(output, entry))
}

fn lookup<'a>(registry: &'a Reference, name: &str) -> Result<(&'a str, &'a CommandSpec)> {
    registry
        .resolve(super::registry::bin_name(name))
        .ok_or_else(|| {
            ShellError::new(
                "not_found",
                format!("Unknown VFS command: {name}. Run `help` to list commands."),
                json!({ "command": name, "status": "unknown" }),
            )
        })
}

fn help(registry: &Reference, selected: Option<(&str, &CommandSpec)>) -> Result<Segment> {
    if let Some((name, spec)) = selected {
        let entry = registry.command_entry(name);
        let output = command_markdown(name, spec, &entry);
        return Ok(document(output, entry));
    }
    Ok(document(list_markdown(registry), Value::Null))
}

fn document(output: String, entry: Value) -> Segment {
    Segment {
        stdout: output.into_bytes(),
        class: Some("browse"),
        result: json!({ "command_spec": entry }),
        ..Segment::default()
    }
}

fn list_markdown(registry: &Reference) -> String {
    let mut groups = BTreeMap::<&str, Vec<(&str, &CommandSpec)>>::new();
    for (name, spec) in &registry.commands {
        groups.entry(&spec.class).or_default().push((name, spec));
    }
    let mut output = concat!(
        "# VFS Commands\n\n",
        "Use `help <command>`, `<command> --help`, or `cat /tools/vfs/commands/<command>/<command>.json` for exact flags, examples, and notes on where VFS semantics differ from GNU.\n\n",
        "Shell: pipes, `;`, newlines, `&&`, `||`, `!`, `$?`, quotes, `#` comments, `<`, `>`, `>>`, `2>`, `&>`, `2>&1`, `>&2`, heredocs (`<<EOF`, `<<'EOF'`, `<<-`), here-strings (`<<<`), and globs (`*`, `?`, `[..]`, `**`) in any path segment.\n",
        "Exit status: 0 success, 1 false/no match/differences, 2 error. No variables, loops, or subshells: use xargs or Code Mode (code_exec).\n",
    ).to_owned();
    for (class, items) in groups {
        output.push_str(&format!("\n## {class}\n"));
        for (name, spec) in items {
            let status = if spec.status == "implemented" {
                "ok"
            } else {
                &spec.status
            };
            output.push_str(&format!("- `{name}` [{status}] - {}\n", spec.description));
        }
    }
    output
}

fn command_markdown(name: &str, spec: &CommandSpec, entry: &Value) -> String {
    let mut output = format!(
        "# {name}\n\n{}\n\n## Usage\n\n`{}`\n\n## Support\n\n- Status: `{}`\n- Class: `{}`\n- Action class: `{}`\n- Permission: {}\n- Output: {}\n",
        spec.description,
        spec.usage,
        spec.status,
        spec.class,
        spec.action_class.as_deref().unwrap_or("none"),
        entry["permission"].as_str().unwrap_or_default(),
        entry["output"].as_str().unwrap_or_default(),
    );
    for (label, values) in [
        ("Aliases", &spec.aliases),
        ("Short flags", &spec.short_flags),
        ("Value options", &spec.value_options),
        ("Long flags", &spec.long_flags),
    ] {
        if !values.is_empty() {
            output.push_str(&format!("- {label}: `{}`\n", values.join("`, `")));
        }
    }
    if spec.numeric_shorthand {
        output.push_str("- Numeric shorthand: supported\n");
    }
    if let Some(aliases) = spec
        .long_aliases
        .as_object()
        .filter(|aliases| !aliases.is_empty())
    {
        let aliases: Vec<_> = aliases
            .iter()
            .map(|(long, short)| format!("`{long}`=`{}`", short.as_str().unwrap_or_default()))
            .collect();
        output.push_str(&format!("- Long aliases: {}\n", aliases.join(", ")));
    }
    for (label, field, tick) in [
        ("Structured alternative", "structured_alternative", "`"),
        ("Unsupported reason", "unsupported_reason", ""),
        ("Suggestion", "suggestion", ""),
    ] {
        if let Some(value) = entry[field].as_str() {
            output.push_str(&format!("- {label}: {tick}{value}{tick}\n"));
        }
    }
    for (key, heading, tick) in [("examples", "Examples", "`"), ("notes", "Notes", "")] {
        if let Some(values) = entry[key].as_array().filter(|values| !values.is_empty()) {
            output.push_str(&format!("\n## {heading}\n"));
            for value in values.iter().filter_map(Value::as_str) {
                output.push_str(&format!("- {tick}{value}{tick}\n"));
            }
        }
    }
    output
}
